import ActivityKit
import BackgroundTasks
import Foundation
import SeimeiKit

/// Manages the local ActivityKit Live Activity lifecycle without APNs push tokens.
@MainActor
final class LiveActivityManager {
    static var backgroundRefreshIdentifier: String {
        let permitted = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [String] ?? []
        return LiveActivityCoordinator.resolveBackgroundRefreshIdentifier(
            permittedIdentifiers: permitted,
            bundleIdentifier: Bundle.main.bundleIdentifier
        )
    }

    private static let foregroundUpdateInterval: TimeInterval = 2.0
    private static let backgroundUpdateInterval: TimeInterval = 4.0

    private var currentActivity: Activity<SeimeiActivityAttributes>?
    private var coordinator = LiveActivityCoordinator()
    private var userDismissedRun = false
    private var operationTask: Task<Void, Never>?
    private var completionTimerTask: Task<Void, Never>?
    private var updateDelayTask: Task<Void, Never>?
    private var pendingUpdate: (
        activity: Activity<SeimeiActivityAttributes>,
        content: ActivityContent<SeimeiActivityAttributes.ContentState>
    )?
    private var lastExecutedUpdateAt: Date?
    private var pendingOnSettled: (@MainActor () -> Void)?

    init() {
        restoreExistingActivities()
    }

    var lastSnapshot: LiveActivitySnapshot? {
        coordinator.lastSnapshot
    }

    var isWorking: Bool {
        coordinator.isWorking
    }

    var hasPendingCompletion: Bool {
        coordinator.hasPendingCompletion
    }

    var hasActiveActivity: Bool {
        activeActivity() != nil
    }

    /// Reattaches to an activity that outlived an app relaunch and ends stale extras.
    private func restoreExistingActivities() {
        let active = Activity<SeimeiActivityAttributes>.activities.filter {
            $0.activityState == .active || $0.activityState == .stale
        }
        guard let first = active.first else { return }
        currentActivity = first
        let effect = coordinator.restore(
            snapshot: first.content.state.snapshot,
            staleDate: first.content.staleDate
        )
        applyRestoredEffect(effect, activity: first)
        for extra in active.dropFirst() {
            enqueue {
                await extra.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    private func applyRestoredEffect(
        _ effect: LiveActivityEffect,
        activity: Activity<SeimeiActivityAttributes>
    ) {
        switch effect {
        case .holdCompletion(_, let dismissAt, let generation):
            scheduleCompletionDismissal(for: activity, dismissAt: dismissAt, generation: generation)
        case .endImmediately(let finalSnapshot):
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await activity.end(finalContent, dismissalPolicy: .immediate)
            }
        default:
            break
        }
    }

    /// Derives the next snapshot and starts, updates, holds completion, or ends the Live Activity in order.
    func sync(
        input: LiveActivityInput,
        isForeground: Bool,
        allowDeferredDismissal: Bool = true,
        onSettled: (@MainActor () -> Void)? = nil
    ) {
        let existing = activeActivity()
        let previousSnapshot = coordinator.lastSnapshot
        let hadPendingCompletion = coordinator.hasPendingCompletion
        let activityIsStale = existing?.activityState == .stale
        let canStart = !userDismissedRun && isForeground && ActivityAuthorizationInfo().areActivitiesEnabled
        let effect = coordinator.sync(
            input: input,
            hasActiveActivity: existing != nil,
            canStartActivity: canStart,
            allowDeferredDismissal: allowDeferredDismissal,
            activityIsStale: activityIsStale
        )

        if !coordinator.isWorking && !coordinator.hasPendingCompletion {
            userDismissedRun = false
            cancelBackgroundRefresh()
        } else if coordinator.hasPendingCompletion {
            userDismissedRun = false
            cancelBackgroundRefresh()
        }

        switch effect {
        case .none:
            if !coordinator.isWorking && !coordinator.hasPendingCompletion {
                onSettled?()
            } else if coordinator.hasPendingCompletion, let onSettled {
                pendingOnSettled = onSettled
            }

        case .start(let snapshot):
            cancelCompletionTimer()
            cancelPendingUpdate()
            pendingOnSettled = nil
            let state = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            let staleDate = Date().addingTimeInterval(LiveActivityCoordinator.activeStaleInterval)
            let attributes = SeimeiActivityAttributes()
            let content = ActivityContent(state: state, staleDate: staleDate)
            do {
                // pushType: nil keeps the Live Activity local and requires no Push Notifications entitlement.
                let created = try Activity<SeimeiActivityAttributes>.request(
                    attributes: attributes,
                    content: content,
                    pushType: nil
                )
                currentActivity = created
                lastExecutedUpdateAt = Date()
            } catch {
                // Live Activities may be disabled or transiently unavailable.
                coordinator.markStartFailed()
            }

        case .update(let snapshot):
            if hadPendingCompletion {
                cancelCompletionTimer()
                pendingOnSettled = nil
            }
            guard let existing else { return }
            let state = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            let staleDate = Date().addingTimeInterval(LiveActivityCoordinator.activeStaleInterval)
            let content = ActivityContent(state: state, staleDate: staleDate)
            let urgent = hadPendingCompletion
                || activityIsStale
                || previousSnapshot?.phase != snapshot.phase
                || previousSnapshot?.needsApproval != snapshot.needsApproval
                || previousSnapshot?.approvalCount != snapshot.approvalCount
                || previousSnapshot?.runningCount != snapshot.runningCount
                || !allowDeferredDismissal
            scheduleUpdate(activity: existing, content: content, isForeground: isForeground, urgent: urgent)

        case .holdCompletion(let snapshot, let dismissAt, let generation):
            cancelCompletionTimer()
            cancelPendingUpdate()
            pendingOnSettled = onSettled
            guard let existing else {
                firePendingOnSettled()
                return
            }
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            // Keep the activity active for 10s so the completion state stays visible in Dynamic Island as well as Lock Screen.
            lastExecutedUpdateAt = Date()
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: dismissAt)
                await existing.update(content)
            }
            scheduleCompletionDismissal(for: existing, dismissAt: dismissAt, generation: generation)

        case .endAfter(let snapshot, let dismissAt):
            cancelCompletionTimer()
            cancelPendingUpdate()
            pendingOnSettled = nil
            guard let existing else {
                onSettled?()
                return
            }
            currentActivity = nil
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: nil)
                await existing.end(content, dismissalPolicy: .after(dismissAt))
                onSettled?()
            }

        case .endImmediately(let finalSnapshot):
            cancelCompletionTimer()
            cancelPendingUpdate()
            pendingOnSettled = nil
            guard let existing else {
                onSettled?()
                return
            }
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await existing.end(finalContent, dismissalPolicy: .immediate)
                onSettled?()
            }
        }
    }

    /// Hands off any active 10-second completion hold to ActivityKit's system dismissal policy before app suspension.
    func flushPendingCompletionToSystem() {
        cancelCompletionTimer()
        cancelPendingUpdate()
        let existing = activeActivity()
        let effect = coordinator.handOffCompletionToSystem()
        let settled = takePendingOnSettled()
        switch effect {
        case .endAfter(let snapshot, let dismissAt):
            guard let existing else {
                settled?()
                return
            }
            currentActivity = nil
            let doneState = SeimeiActivityAttributes.ContentState(snapshot: snapshot)
            enqueue {
                let content = ActivityContent(state: doneState, staleDate: nil)
                await existing.end(content, dismissalPolicy: .after(dismissAt))
                settled?()
            }
        case .endImmediately(let finalSnapshot):
            guard let existing else {
                settled?()
                return
            }
            currentActivity = nil
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            enqueue {
                await existing.end(finalContent, dismissalPolicy: .immediate)
                settled?()
            }
        default:
            settled?()
        }
    }

    /// Immediately dismisses any active Live Activity (e.g. on logout or unpair).
    func endImmediately() {
        cancelCompletionTimer()
        cancelPendingUpdate()
        pendingOnSettled = nil
        coordinator.reset()
        userDismissedRun = false
        cancelBackgroundRefresh()
        let toEnd = Activity<SeimeiActivityAttributes>.activities
        currentActivity = nil
        guard !toEnd.isEmpty else { return }
        enqueue {
            for activity in toEnd {
                await activity.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    /// Schedules a BGAppRefreshTask to check server status and settle the Island if suspended.
    func scheduleBackgroundRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: Self.backgroundRefreshIdentifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60)
        try? BGTaskScheduler.shared.submit(request)
    }

    func cancelBackgroundRefresh() {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.backgroundRefreshIdentifier)
    }

    /// Flushes any coalesced Live Activity update immediately before app suspension.
    func flushPendingUpdateIfNeeded() {
        updateDelayTask?.cancel()
        updateDelayTask = nil
        flushPendingUpdate()
    }

    func waitForPendingOperations() async {
        flushPendingUpdateIfNeeded()
        _ = await operationTask?.value
    }

    private func scheduleUpdate(
        activity: Activity<SeimeiActivityAttributes>,
        content: ActivityContent<SeimeiActivityAttributes.ContentState>,
        isForeground: Bool,
        urgent: Bool
    ) {
        pendingUpdate = (activity, content)
        if urgent {
            updateDelayTask?.cancel()
            updateDelayTask = nil
            flushPendingUpdate()
            return
        }
        let minInterval = isForeground ? Self.foregroundUpdateInterval : Self.backgroundUpdateInterval
        let elapsed = lastExecutedUpdateAt.map { Date().timeIntervalSince($0) } ?? minInterval
        let remaining = max(0, minInterval - elapsed)
        if remaining == 0 {
            updateDelayTask?.cancel()
            updateDelayTask = nil
            flushPendingUpdate()
            return
        }
        guard updateDelayTask == nil else { return }
        updateDelayTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(remaining))
            guard let self, !Task.isCancelled else { return }
            self.updateDelayTask = nil
            self.flushPendingUpdate()
        }
    }

    private func flushPendingUpdate() {
        guard let next = pendingUpdate else { return }
        pendingUpdate = nil
        lastExecutedUpdateAt = Date()
        enqueue {
            await next.activity.update(next.content)
        }
    }

    private func cancelPendingUpdate() {
        updateDelayTask?.cancel()
        updateDelayTask = nil
        pendingUpdate = nil
    }

    private func scheduleCompletionDismissal(
        for activity: Activity<SeimeiActivityAttributes>,
        dismissAt: Date,
        generation: UInt64
    ) {
        let delay = max(0, dismissAt.timeIntervalSinceNow)
        completionTimerTask = Task { @MainActor [weak self] in
            if delay > 0 {
                try? await Task.sleep(for: .seconds(delay))
            }
            guard let self, !Task.isCancelled else { return }
            let effect = self.coordinator.completionTimerFired(generation: generation)
            guard case .endImmediately(let finalSnapshot) = effect else { return }
            self.completionTimerTask = nil
            self.cancelPendingUpdate()
            if self.currentActivity?.id == activity.id {
                self.currentActivity = nil
            }
            let settled = self.takePendingOnSettled()
            let finalContent = finalSnapshot.map {
                ActivityContent(state: SeimeiActivityAttributes.ContentState(snapshot: $0), staleDate: nil)
            }
            self.enqueue {
                await activity.end(finalContent, dismissalPolicy: .immediate)
                settled?()
            }
        }
    }

    private func cancelCompletionTimer() {
        completionTimerTask?.cancel()
        completionTimerTask = nil
    }

    private func takePendingOnSettled() -> (@MainActor () -> Void)? {
        let cb = pendingOnSettled
        pendingOnSettled = nil
        return cb
    }

    private func firePendingOnSettled() {
        takePendingOnSettled()?()
    }

    private func activeActivity() -> Activity<SeimeiActivityAttributes>? {
        if let current = currentActivity {
            switch current.activityState {
            case .active, .stale:
                // A stale Live Activity stays alive and returns to .active on the next update.
                return current
            case .dismissed:
                if !coordinator.hasPendingCompletion {
                    userDismissedRun = true
                }
                currentActivity = nil
            case .ended:
                currentActivity = nil
            @unknown default:
                currentActivity = nil
            }
        }
        if let found = Activity<SeimeiActivityAttributes>.activities.first(where: {
            $0.activityState == .active || $0.activityState == .stale
        }) {
            currentActivity = found
            return found
        }
        return nil
    }

    /// Serializes ActivityKit async calls on the main actor so rapid updates and ends stay in order.
    private func enqueue(_ work: @escaping @MainActor () async -> Void) {
        let previous = operationTask
        operationTask = Task { @MainActor in
            _ = await previous?.value
            await work()
        }
    }
}
