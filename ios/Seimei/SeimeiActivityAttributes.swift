import ActivityKit
import Foundation
import SeimeiKit

/// ActivityKit attributes and dynamic state shared between Seimei and SeimeiWidgets.
struct SeimeiActivityAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable, Sendable {
        var title: String
        var detail: String
        var runningCount: Int
        var needsApproval: Bool
        var approvalCount: Int
        var startedAt: Date
        var phase: LiveActivityPhase
        var route: LiveActivityRoute
        var items: [LiveActivityTaskItem]
        var extraCount: Int
        var completedSteps: Int
        var totalSteps: Int
        var completedTasks: Int
        var totalTasks: Int
        var finishedAt: Date?

        init(snapshot: LiveActivitySnapshot) {
            self.title = snapshot.title
            self.detail = snapshot.detail
            self.runningCount = snapshot.runningCount
            self.needsApproval = snapshot.needsApproval
            self.approvalCount = snapshot.approvalCount
            self.startedAt = snapshot.startedAt
            self.phase = snapshot.phase
            self.route = snapshot.route
            self.items = snapshot.items
            self.extraCount = snapshot.extraCount
            self.completedSteps = snapshot.completedSteps
            self.totalSteps = snapshot.totalSteps
            self.completedTasks = snapshot.completedTasks
            self.totalTasks = snapshot.totalTasks
            self.finishedAt = snapshot.finishedAt
        }

        private enum CodingKeys: String, CodingKey {
            case title, detail, runningCount, needsApproval, approvalCount
            case startedAt, phase, route, items, extraCount
            case completedSteps, totalSteps, completedTasks, totalTasks, finishedAt
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            self.title = try c.decode(String.self, forKey: .title)
            self.detail = try c.decode(String.self, forKey: .detail)
            self.runningCount = try c.decode(Int.self, forKey: .runningCount)
            self.needsApproval = try c.decode(Bool.self, forKey: .needsApproval)
            self.approvalCount = try c.decodeIfPresent(Int.self, forKey: .approvalCount) ?? 0
            self.startedAt = try c.decode(Date.self, forKey: .startedAt)
            self.phase = try c.decode(LiveActivityPhase.self, forKey: .phase)
            self.route = try c.decode(LiveActivityRoute.self, forKey: .route)
            self.items = try c.decodeIfPresent([LiveActivityTaskItem].self, forKey: .items) ?? []
            self.extraCount = max(0, try c.decodeIfPresent(Int.self, forKey: .extraCount) ?? 0)
            self.completedSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .completedSteps) ?? 0)
            self.totalSteps = max(0, try c.decodeIfPresent(Int.self, forKey: .totalSteps) ?? 0)
            self.completedTasks = max(0, try c.decodeIfPresent(Int.self, forKey: .completedTasks) ?? 0)
            self.totalTasks = max(0, try c.decodeIfPresent(Int.self, forKey: .totalTasks) ?? 0)
            self.finishedAt = try c.decodeIfPresent(Date.self, forKey: .finishedAt)
        }

        var totalItemCount: Int {
            max(runningCount, items.count + extraCount)
        }

        var snapshot: LiveActivitySnapshot {
            LiveActivitySnapshot(
                title: title,
                detail: detail,
                runningCount: runningCount,
                needsApproval: needsApproval,
                approvalCount: approvalCount,
                startedAt: startedAt,
                phase: phase,
                route: route,
                items: items,
                extraCount: extraCount,
                completedSteps: completedSteps,
                totalSteps: totalSteps,
                completedTasks: completedTasks,
                totalTasks: totalTasks,
                finishedAt: finishedAt
            )
        }

        var progressFraction: Double? { snapshot.progressFraction }
        var progressLabel: String? { snapshot.progressLabel }
        var compactProgressBadge: String? { snapshot.compactProgressBadge }
        var finishedDurationText: String? { snapshot.finishedDurationText }
    }
}
