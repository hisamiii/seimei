import XCTest
@testable import SeimeiKit

final class UsageTests: XCTestCase {
    func testUsageSnapshotParsesServerPoolsAndProjections() {
        let raw: [String: Any] = [
            "type": "usage",
            "harness": "agy",
            "by_harness": [
                "agy": [
                    "title": "Antigravity",
                    "source": "agy",
                    "status": "allowed",
                    "updated": 1_800_000_000.0,
                    "week_label": "Quota week",
                    "pools": [
                        [
                            "name": "Gemini",
                            "primary": true,
                            "windows": [
                                [
                                    "key": "five_hour",
                                    "label": "5-hour",
                                    "utilization": 0.85,
                                    "resets_at": 1_800_003_600.0,
                                    "stale": false,
                                    "tone": "warn",
                                    "span_sec": 18000,
                                    "projection": ["text": "Hits limit in ~1h", "tone": "warn"],
                                ],
                                [
                                    "key": "seven_day",
                                    "label": "Weekly",
                                    "utilization": 0.25,
                                    "resets_at": 1_800_086_400.0,
                                    "stale": false,
                                    "tone": "ok",
                                    "span_sec": 604800,
                                    "projection": ["text": "~50% by reset", "tone": "ok"],
                                ],
                            ],
                        ],
                        [
                            "name": "Third-party & GPT",
                            "primary": false,
                            "windows": [
                                [
                                    "key": "3p-5h",
                                    "label": "5-hour",
                                    "utilization": 0.4,
                                    "resets_at": 1_800_003_600.0,
                                    "stale": false,
                                    "tone": "ok",
                                    "span_sec": 18000,
                                ],
                            ],
                        ],
                    ],
                ],
            ],
        ]

        let snap = UsageSnapshot(json: raw)
        XCTAssertEqual(snap.harness, "agy")
        XCTAssertEqual(snap.fiveHourUtilization ?? -1, 0.85, accuracy: 0.0001)
        let agy = snap.byHarness["agy"]
        XCTAssertEqual(agy?.weekLabel, "Quota week")
        XCTAssertEqual(agy?.primaryPool?.name, "Gemini")
        XCTAssertEqual(agy?.primaryPool?.windows.count, 2)
        XCTAssertEqual(agy?.primaryPool?.windows[0].tone, "warn")
        XCTAssertEqual(agy?.primaryPool?.windows[0].projection?.text, "Hits limit in ~1h")
        XCTAssertEqual(agy?.secondaryPools.count, 1)
        XCTAssertEqual(agy?.secondaryPools[0].name, "Third-party & GPT")
    }

    func testUsageTodayAndCostParseServerDerivedAnalyticsAndNestedCache() {
        let todayRaw: [String: Any] = [
            "type": "usage_today",
            "by_harness": [
                "builtin": [
                    "title": "Built-in",
                    "week_label": "Quota week",
                    "has_weekly_quota": true,
                    "day_split": ["yours_usd": 4.2, "agents_usd": 9.8],
                    "week_split": ["yours_usd": 12.0, "agents_usd": 38.0],
                    "day": [
                        [
                            "harness": "builtin",
                            "id": "s1",
                            "name": "ios-sync",
                            "who": "shikigami",
                            "worker_id": "w42",
                            "state": "working",
                            "model": "vendor-opus-4-6",
                            "display_model": "Opus 4.6",
                            "short_model": "Opus 4.6",
                            "calls": 12,
                            "input": 5000,
                            "cache_read": 90000,
                            "cache_write": 5000,
                            "output": 4000,
                            "usd": 2.35,
                            "cache_hit_pct": 90.0,
                            "cache_pct": "90.0%",
                            "cache_tone": "ok",
                            "role_label": "working",
                            "share_text": "~3.2% weekly, 24% today",
                            "time_text": "10m, busy 8m",
                            "reopened_text": "Never",
                        ],
                    ],
                    "week": [],
                ],
            ],
        ]

        let today = UsageTodaySnapshot(json: todayRaw)
        let cl = today.byHarness["builtin"]
        XCTAssertEqual(cl?.weekLabel, "Quota week")
        XCTAssertEqual(cl?.dayYoursUsd ?? -1, 4.2, accuracy: 0.001)
        XCTAssertEqual(cl?.dayAgentsUsd ?? -1, 9.8, accuracy: 0.001)
        XCTAssertEqual(cl?.day.count, 1)
        let row = cl?.day[0]
        XCTAssertEqual(row?.displayModel, "Opus 4.6")
        XCTAssertEqual(row?.cachePct, "90.0%")
        XCTAssertEqual(row?.cacheTone, "ok")
        XCTAssertEqual(row?.roleLabel, "working")
        XCTAssertEqual(row?.workerId, "w42")
        XCTAssertEqual(row?.totalTokens, 104_000)

        let costRaw: [String: Any] = [
            "type": "cost",
            "by_harness": [
                "builtin": [
                    "title": "Built-in",
                    "week_label": "Quota week",
                    "has_weekly_quota": true,
                    "prices_checked": "2026-12-01",
                    "estimated": false,
                    "yield": [
                        "usd_week": 50.0,
                        "weekly_utilization": 0.25,
                        "at_100_pct": 200.0,
                        "per_pct": 2.0,
                    ],
                    "day": ["usd": 14.0, "messages": 20, "total_tokens": 500_000, "output_tokens": 20_000, "input_tokens": 480_000, "model_list": []],
                    "week": [
                        "usd": 50.0,
                        "messages": 80,
                        "total_tokens": 2_000_000,
                        "output_tokens": 90_000,
                        "input_tokens": 1_910_000,
                        "model_split": "80% Opus 4.6, 20% Sonnet",
                        "model_list": [
                            ["id": "vendor-opus-4-6", "display_model": "Opus 4.6", "short_model": "Opus 4.6", "share_pct": 80, "usd": 40.0, "input": 1000, "cache_read": 9000, "cache_write": 500, "output": 2000, "total_tokens": 12500],
                            ["id": "vendor-sonnet-4-6", "display_model": "Sonnet 4.6", "short_model": "Sonnet", "share_pct": 20, "usd": 10.0, "input": 500, "cache_read": 4000, "cache_write": 100, "output": 1000, "total_tokens": 5600],
                        ],
                    ],
                    "all": ["usd": 120.0, "messages": 200, "total_tokens": 5_000_000, "output_tokens": 200_000, "input_tokens": 4_800_000, "model_list": []],
                    "cache": [
                        "ttl_kind": "explicit",
                        "day": [
                            "hit_rate": 0.873,
                            "hit_pct": "87.3%",
                            "cache_tone": "ok",
                            "invalidation_rate": 0.125,
                            "invalidation_pct": "12.5%",
                            "invalidation_tone": "warn",
                            "saved_usd": 18.4,
                            "continuing_turns": 40,
                            "rebuilds": 5,
                            "ttl_display": ["label": "TTL", "val": "1h", "note": "From 1h cache writes"],
                            "cause_list": [
                                ["key": "ttl", "label": "TTL", "count": 3, "tone": ""],
                                ["key": "mid", "label": "mid-context", "count": 2, "tone": ""],
                            ],
                            "invalidation_summary": ["text": "5 rebuilds", "hot": false],
                            "flagged_sessions": [
                                ["id": "s9", "name": "noisy", "model": "vendor-sonnet-4-6", "display_model": "Sonnet 4.6", "cache_pct": "42.0%", "cache_tone": "bad", "total_in": 150_000],
                            ],
                        ],
                        "week": [
                            "hit_rate": 0.91,
                            "hit_pct": "91.0%",
                            "cache_tone": "ok",
                            "invalidation_rate": 0.05,
                            "invalidation_pct": "5.0%",
                            "invalidation_tone": "ok",
                            "saved_usd": 64.0,
                            "continuing_turns": 140,
                            "rebuilds": 7,
                            "ttl_display": ["label": "TTL", "val": "1h", "note": "From 1h cache writes"],
                            "cause_list": [],
                            "invalidation_summary": ["text": "7 rebuilds", "hot": false],
                            "flagged_sessions": [],
                        ],
                    ],
                ],
            ],
        ]

        let cost = CostSnapshot(json: costRaw)
        let hc = cost.byHarness["builtin"]
        XCTAssertEqual(hc?.weekLabel, "Quota week")
        XCTAssertEqual(hc?.yield?.at100Pct ?? -1, 200.0, accuracy: 0.001)
        XCTAssertEqual(hc?.yield?.perPct ?? -1, 2.0, accuracy: 0.001)
        XCTAssertEqual(hc?.week.modelList.count, 2)
        XCTAssertEqual(hc?.week.modelList[0].displayModel, "Opus 4.6")
        XCTAssertEqual(hc?.cacheTtlKind, "explicit")
        XCTAssertEqual(hc?.cacheDay?.hitPct, "87.3%")
        XCTAssertEqual(hc?.cacheDay?.invalidationPct, "12.5%")
        XCTAssertEqual(hc?.cacheDay?.invalidationTone, "warn")
        XCTAssertEqual(hc?.cacheDay?.ttlDisplay?.val, "1h")
        XCTAssertEqual(hc?.cacheDay?.causeList.count, 2)
        XCTAssertEqual(hc?.cacheDay?.flaggedSessions.count, 1)
        XCTAssertEqual(hc?.cacheWeek?.hitPct, "91.0%")
    }

    func testHumanizeWindowKey() {
        XCTAssertEqual(humanizeWindowKey("five_hour"), "5-hour")
        XCTAssertEqual(humanizeWindowKey("seven_day"), "Weekly")
        XCTAssertEqual(humanizeWindowKey("seven_day_sonnet"), "Weekly Sonnet")
        XCTAssertEqual(humanizeWindowKey("custom_daily_cap"), "Custom Daily Cap")
    }

    func testUsageSnapshotHidesStaleNonPrimaryHarness() {
        let now = 1_800_100_000.0
        let raw: [String: Any] = [
            "harness": "agy",
            "by_harness": [
                "agy": [
                    "title": "Primary", "updated": now - 90_000,
                    "windows": ["five_hour": ["utilization": 0.2, "resets_at": now - 3600]],
                ],
                "stale_other": [
                    "title": "Old", "updated": now - 90_000,
                    "windows": ["five_hour": ["utilization": 0.5, "resets_at": now - 3600]],
                ],
                "fresh_other": [
                    "title": "Fresh", "updated": now - 1000,
                    "windows": ["five_hour": ["utilization": 0.1, "resets_at": now + 3600]],
                ],
            ],
        ]
        let snap = UsageSnapshot(json: raw, now: now)
        XCTAssertEqual(snap.orderedKeys, ["agy", "fresh_other"])
        XCTAssertNil(snap.byHarness["stale_other"])
    }
}
