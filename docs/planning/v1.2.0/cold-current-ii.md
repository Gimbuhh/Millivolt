# Cold Current II · M4

[Planning index](README.md) · [HUD controls](specification.md#73-hud)

## Scored work

| Workload | What it emphasizes | What it helps evaluate |
|---|---|---|
| **General rendering** | Existing Cold Current pipeline | Overall performance |
| **Shader-intensive** | Complex lighting, materials and calculations | Core frequency and computational stability |
| **Memory-intensive** | Texture sampling, larger render targets and memory traffic | Memory performance and stability |
| **Geometry-intensive** | Additional visible geometry, instances and shadows | Geometry processing and mixed workloads |
| **Mixed rendering** | Several demanding effects simultaneously | Performance under combined pressure |

Keep the scored route identical across profiles. Report individual workload measurements so an aggregate gain cannot conceal a regression. Record the workload version and distinguish windowed presentation from background rendering. Investigate GPU timestamps separately before adopting them.

## Stability work

| Test | Simulates |
|---|---|
| Sustained maximum load | Demanding gameplay |
| Rapid load transitions | Moving between simple and complex scenes |
| Light load at full boost | Lightweight and older games |
| Intermediate load | Menus and moderately demanding games |
| Frame-limited rendering | Games with FPS caps |
| Idle-to-load transitions | Returning to a game after inactivity |
| Load-to-idle transitions | Opening menus and switching applications |
| Memory pressure | Texture-heavy games |
| Combined core and memory load | Demanding modern games |
| Rapid repeated transitions | Frequently changing GPU operating points |

Calibrate pacing and load against the operating clocks actually reached on each card. Record time spent in the target bands and transitions between them. A requested load alone cannot establish coverage. Keep the initial five-minute verification and improve its diversity before considering shorter runs.

## Presentation

Keep the renderer-owned window and direct GPU presentation. Preserve the underlying workload when hiding the window. Cinematic is the default, with Compact and Detailed alternatives. H cycles layouts, F11 toggles fullscreen and Esc leaves fullscreen. Offer complete HUD hiding separately. Retire the early Minimal variant. Keep Stop accessible and immediate. A skippable introduction, if used, stays outside scoring and out of Auto-tune.

Validate any environment expansion against workload coverage and resource budgets. Ray tracing and additional environments remain outside this release.
