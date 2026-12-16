# Resource budgets · M1 and M11

[Planning index](README.md) · [Relative release limits](acceptance-criteria.md#8-resource-consumption)

These are provisional engineering targets. Measure the v1.1.0 baseline before adopting budgets. Record Millivolt processes separately from shared services and Stream Deck, alongside total system impact.

| Metric | Proposed target |
|---|---:|
| Tray idle CPU usage | Below 0.1% average |
| Tuning only, tray CPU usage | As close to zero as practical |
| Tray idle GPU usage | No unnecessary rendering |
| Additional idle GPU power | No measurable sustained increase |
| Desktop and service RAM in tray | Under 50 MB private working set |
| Active desktop RAM | Under 100 MB private working set |
| Gaming FPS overhead with overlay | Below 0.5% where measurable |
| Gaming FPS overhead without overlay | Indistinguishable from baseline |
| Window restoration from tray | Under 150 ms |
| Cold application startup | Under 1 second |
| Background network activity | None outside authorized operations |
| Unnecessary idle disk writes | Zero |

| Optimization | Plan |
|---|---|
| Establish measurable resource budgets | Yes |
| Automatic resource adaptation | Yes |
| Demand-driven hardware telemetry | Yes |
| Minimize idle GPU power impact | High priority |
| Selective desktop UI updates | Yes |
| Cache reusable visual resources | Yes |
| Lazy-load historical results | Yes |
| Preserve overlay visual quality | Yes |
| Optimize Stream Deck rendering | Yes |
| Cold Current resource reuse | Yes |
| Investigate persistent workload processes | Measure first |
| Compact historical storage | Yes |
| Settings storage management | If justified |
| Binary and installer optimization | Yes |
| Automated resource regression checks | Yes |
| Long-running endurance tests | Yes |
| Investigate lightweight tray architecture | Measure first |
| Separate user-facing low-resource mode | No |
| Sacrifice accuracy or safety for speed | No |

Check visible, minimized and tray-only use, Tuning only, overlay activity, connected and disconnected Stream Deck, and active workloads. Measure CPU, private memory, GPU idle behavior, disk writes, startup, restoration and post-test cleanup. Exercise repeated open, resize, hide, restore and renderer teardown cycles. Prefer event-driven work and preserve sampling fidelity during measurement.
