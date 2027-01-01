import ActivityKit
import BackgroundTasks
import Foundation
import SeimeiKit

/// Manages the local ActivityKit Live Activity lifecycle without APNs push tokens.
@MainActor
final class LiveActivityManager {
    static var backgroundRefreshIdentifier: String {
        let permitted = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [String] ?? []
        return LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(permittedIdentifiers: permitted, bundleIdentifier: Bundle.main.bundleIdentifier)
    }

    private static let foregroundUpdateInterval: TimeInterval = 2.0
    private static let backgroundUpdateInterval: TimeInterval = 4.0

    private var currentActivity: Activity<SeimeiActivityAttributes>?
    private var coordinator = LiveActivityCoordinator()
    private var userDismissedRun = false
    private var operationTask: Task<Void, Never>?
    private var completionTimerTask: Task<Void, Never>?
    private var updateDelayTask: Task<Void, Never>?
    private var pendingUpdate: (activity: Activity<SeimeiActivityAttributes>, content: ActivityContent<SeimeiActivityAttributes.ContentState>)?
    private var lastExecutedUpdateAt: Date?
    private var pendingOnSettled: (@MainActor () -> Void)?

    init() { restoreExistingActivities() }

    var lastSnapshot: LiveActivitySnapshot? { coordinator.lastSnapshot }
    var isWorking: Bool { coordinator.isWorking }
    var hasPendingCompletion: Bool { coordinator.hasPendingCompletion }
    var hasActiveActivity: Bool { activeActivity() != nil }

    private func restoreExistingActivities() {
        let active = Activity<SeimeiActivityAttributes>.activities.filter { $0.activityState == .active || $0.activityState == .stale }
        guard let first = active.first else { return }
        currentActivity = first
        switch coordinator.restore(snapshot: first.content.state.snapshot, staleDate: first.content.staleDate) {
        case .holdCompletion(_, let dismissAt, let generation):
            scheduleCompletionDismissal(for: first, dismissAt: dismissAt, generation: generation)
        case .endImmediately(let finalSnapshot):
            endActivity(first, snapshot: finalSnapshot, policy: .immediate, onSettled: nil)
        default: break
        }
        for extra in active.dropFirst() { enqueue { await extra.end(nil, dismissalPolicy: .immediate) } }
    }

    /// Derives the next snapshot and starts, updates, holds completion, or ends the Live Activity in order.
    func sync(
        input: LiveActivityInput, isForeground: Bool,
        allowDeferredDismissal: Bool = true, onSettled: (@MainActor () -> Void)? = nil
    ) {
        let existing = activeActivity(), prev = coordinator.lastSnapshot
        let hadPending = coordinator.hasPendingCompletion, isStale = existing?.activityState == .stale
        let canStart = !userDismissedRun && isForeground && ActivityAuthorizationInfo().areActivitiesEnabled
        let effect = coordinator.sync(
            input: input, hasActiveActivity: existing != nil, canStartActivity: canStart,
            allowDeferredDismissal: allowDeferredDismissal, activityIsStale: isStale
        )

        if !coordinator.isWorking {
            userDismissedRun = false; cancelBackgroundRefresh()
        }

        switch effect {
        case .none:
            if !coordinator.isWorking && !coordinator.hasPendingCompletion { onSettled?() }
            else if coordinator.hasPendingCompletion, let onSettled { pendingOnSettled = onSettled }

        case .start(let snapshot):
            cancelTimers(); pendingOnSettled = nil
            let content = ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: snapshot), staleDate: Date().addingTimeInterval(LiveActivityCoordinator.activeStaleInterval))
            do {
                currentActivity = try Activity<SeimeiActivityAttributes>.request(attributes: SeimeiActivityAttributes(), content: content, pushType: nil)
                lastExecutedUpdateAt = Date()
            } catch {
                coordinator.markStartFailed()
            }

        case .update(let snapshot):
            if hadPending { cancelCompletionTimer(); pendingOnSettled = nil }
            guard let existing else { return }
            let content = ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: snapshot), staleDate: Date().addingTimeInterval(LiveActivityCoordinator.activeStaleInterval))
            let urgent = hadPending || isStale || !allowDeferredDismissal
                || prev?.phase != snapshot.phase || prev?.needsApproval != snapshot.needsApproval
                || prev?.approvalCount != snapshot.approvalCount || prev?.runningCount != snapshot.runningCount
            scheduleUpdate(activity: existing, content: content, isForeground: isForeground, urgent: urgent)

        case .holdCompletion(let snapshot, let dismissAt, let generation):
            cancelTimers(); pendingOnSettled = onSettled
            guard let existing else { takePendingOnSettled()?(); return }
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            lastExecutedUpdateAt = Date()
            enqueue { await existing.update(ActivityContent(state: doneState, staleDate: dismissAt)) }
            scheduleCompletionDismissal(for: existing, dismissAt: dismissAt, generation: generation)

        case .endAfter(let snapshot, let dismissAt):
            cancelTimers(); pendingOnSettled = nil
            endActivity(existing, snapshot: snapshot, policy: .after(dismissAt), onSettled: onSettled)

        case .endImmediately(let finalSnapshot):
            cancelTimers(); pendingOnSettled = nil
            endActivity(existing, snapshot: finalSnapshot, policy: .immediate, onSettled: onSettled)
        }
    }

    /// Hands off any active 10-second completion hold to ActivityKit's system dismissal policy before app suspension.
    func flushPendingCompletionToSystem() {
        cancelTimers()
        let existing = activeActivity(), effect = coordinator.handOffCompletionToSystem(), settled = takePendingOnSettled()
        switch effect {
        case .endAfter(let snapshot, let dismissAt): endActivity(existing, snapshot: snapshot, policy: .after(dismissAt), onSettled: settled)
        case .endImmediately(let snapshot): endActivity(existing, snapshot: snapshot, policy: .immediate, onSettled: settled)
        default: settled?()
        }
    }

    /// Immediately dismisses any active Live Activity (e.g. on logout or unpair).
    func endImmediately() {
        cancelTimers(); pendingOnSettled = nil; coordinator.reset(); userDismissedRun = false; cancelBackgroundRefresh()
        let toEnd = Activity<SeimeiActivityAttributes>.activities; currentActivity = nil
        guard !toEnd.isEmpty else { return }
        enqueue { for a in toEnd { await a.end(nil, dismissalPolicy: .immediate) } }
    }

    func scheduleBackgroundRefresh() {
        let req = BGAppRefreshTaskRequest(identifier: Self.backgroundRefreshIdentifier)
        req.earliestBeginDate = Date(timeIntervalSinceNow: 60)
        try? BGTaskScheduler.shared.submit(req)
    }

    func cancelBackgroundRefresh() { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.backgroundRefreshIdentifier) }
    func flushPendingUpdateIfNeeded() { updateDelayTask?.cancel(); updateDelayTask = nil; flushPendingUpdate() }
    func waitForPendingOperations() async { flushPendingUpdateIfNeeded(); _ = await operationTask?.value }

    private func endActivity(
        _ activity: Activity<SeimeiActivityAttributes>?, snapshot: LiveActivitySnapshot?,
        policy: ActivityUIDismissalPolicy, onSettled: (@MainActor () -> Void)?
    ) {
        guard let activity else { onSettled?(); return }
        if currentActivity?.id == activity.id { currentActivity = nil }
        let content = snapshot.map { ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil) }
        enqueue { await activity.end(content, dismissalPolicy: policy); onSettled?() }
    }

    private func scheduleUpdate(
        activity: Activity<SeimeiActivityAttributes>, content: ActivityContent<SeimeiActivityAttributes.ContentState>,
        isForeground: Bool, urgent: Bool
    ) {
        pendingUpdate = (activity, content)
        let minInterval = isForeground ? Self.foregroundUpdateInterval : Self.backgroundUpdateInterval
        let remaining = urgent ? 0 : max(0, minInterval - (lastExecutedUpdateAt.map { Date().timeIntervalSince($0) } ?? minInterval))
        if remaining == 0 { updateDelayTask?.cancel(); updateDelayTask = nil; flushPendingUpdate(); return }
        guard updateDelayTask == nil else { return }
        updateDelayTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(remaining))
            guard let self, !Task.isCancelled else { return }
            self.updateDelayTask = nil; self.flushPendingUpdate()
        }
    }

    private func flushPendingUpdate() {
        guard let next = pendingUpdate else { return }
        pendingUpdate = nil; lastExecutedUpdateAt = Date()
        enqueue { await next.activity.update(next.content) }
    }

    private func cancelTimers() { cancelCompletionTimer(); cancelPendingUpdate() }
    private func cancelPendingUpdate() { updateDelayTask?.cancel(); updateDelayTask = nil; pendingUpdate = nil }
    private func cancelCompletionTimer() { completionTimerTask?.cancel(); completionTimerTask = nil }
    private func takePendingOnSettled() -> (@MainActor () -> Void)? { let cb = pendingOnSettled; pendingOnSettled = nil; return cb }

    private func scheduleCompletionDismissal(for activity: Activity<SeimeiActivityAttributes>, dismissAt: Date, generation: UInt64) {
        let delay = max(0, dismissAt.timeIntervalSinceNow)
        completionTimerTask = Task { @MainActor [weak self] in
            if delay > 0 { try? await Task.sleep(for: .seconds(delay)) }
            guard let self, !Task.isCancelled else { return }
            guard case .endImmediately(let finalSnapshot) = self.coordinator.completionTimerFired(generation: generation) else { return }
            self.completionTimerTask = nil; self.cancelPendingUpdate()
            self.endActivity(activity, snapshot: finalSnapshot, policy: .immediate, onSettled: self.takePendingOnSettled())
        }
    }

    private func activeActivity() -> Activity<SeimeiActivityAttributes>? {
        if let cur = currentActivity {
            switch cur.activityState {
            case .active, .stale: return cur
            case .dismissed: if !coordinator.hasPendingCompletion { userDismissedRun = true }; currentActivity = nil
            case .ended: currentActivity = nil
            @unknown default: currentActivity = nil
            }
        }
        if let found = Activity<SeimeiActivityAttributes>.activities.first(where: { $0.activityState == .active || $0.activityState == .stale }) {
            currentActivity = found; return found
        }
        return nil
    }

    private func enqueue(_ work: @escaping @MainActor () async -> Void) {
        let prev = operationTask
        operationTask = Task { @MainActor in _ = await prev?.value; await work() }
    }
}
