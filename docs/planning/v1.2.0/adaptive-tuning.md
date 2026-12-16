# Adaptive tuning · M5–M8

[Planning index](README.md) · [Goals and search stages](specification.md#3-auto-tune-20)

## Curve generation

Derive the protected low region from this card’s reference points. Taper offsets across intermediate points into the target, preserving supported ordering and quantization. Compare the entire applied curve with the intended curve. A matching cap alone cannot establish that the driver accepted the intermediate points. Verify upstream support and document the evidence before depending on it.

Keep deterministic curve calculations independently testable. The desktop can preview a curve, but the service must regenerate and validate it from protected inputs. Never let a preview, imported curve or historical measurement grant permission to apply settings.

| Decision | Plan |
|---|---|
| Adaptive tapering | Default for new profiles after validation |
| Protected idle region | Calculated individually from the GPU's reference curve |
| Multi-point curves | Use when measured evidence justifies them |
| Existing profiles | Preserve their exact original behavior |
| Existing profile upgrades | Optional, creating a separate verified copy |
| Individual point editing | Defer. Use the guided Focus editor. |
| Curve-specific safety margins | Investigate |
| Full-curve read-back validation | Required |
| Curve generation location | Protected hardware service |
| Result quality versus duration | Quality always wins |

## Candidate selection

Use a shared set of effective configurations across the selected goals. Include the whole curve and memory offset in the identity. Deduplicate after rounding to supported points. Keep deliberate repeat measurements separate from redundant exploration.

Start with Stock, explore promising regions coarsely, then refine where measurements could change the winner. Compare only verified candidates under equivalent conditions. Reject dominated choices and retain evidence of why each candidate was skipped. For Balanced, look for diminishing FPS gains per additional watt within the agreed constraints. If there is no clear turning point, fall back to the halfway power budget between Efficiency and Performance.

Stop refining a goal only after finding a qualifying candidate, checking nearby alternatives, establishing margins and resolving uncertainty that could change the outcome. Bound search time, retries and resets. If the budget runs out, explain missing goals and preserve only completed verified results.

| Decision | Plan |
|---|---|
| Search algorithm | Deterministic hybrid adaptive search |
| Core and memory optimization | Joint refinement |
| Efficiency memory optimization | Yes, when worthwhile |
| Balanced selection | Diminishing returns with a fallback |
| Historical learning | Automatic, with Start fresh |
| Progressive verified results | Yes |
| Goal consolidation | Yes |
| Five-minute verification | Preserve initially |
| Bayesian optimization | Evaluate later |
| Separate Fast mode | No |

**Start fresh** ignores historical guidance for this run without deleting previous results or bypassing safety checks. Retain the possibility of exploring regions outside historical successes.

## Memory

Share a coarse sweep, then revisit the core and memory combination per goal. Recheck bandwidth gains against memory-sensitive rendering, integrity, frame times and total power. Prefer a smaller offset when improvements are indistinguishable. A failing combination does not identify which component failed. Isolate memory with a Stock-memory comparison and repeat full verification for the selected pair.

| Decision | Plan |
|---|---|
| Allow memory optimization for Efficiency | Yes |
| Optimize memory independently for each goal | Yes |
| Share initial memory exploration | Yes |
| Optimize core and memory together | Yes |
| Retain dedicated bandwidth testing | Yes |
| Add memory-sensitive rendering | Yes |
| Expand memory integrity checks | Yes |
| Introduce memory safety margins | Yes, calibrated through testing |
| Prefer lower offsets for equivalent results | Yes |
| Investigate VRAM temperature | Yes |
| Allow disabling memory optimization | Yes, under Advanced options |
| Add manual memory search controls | No |
| Require additional drivers | No |
| Automatically select the highest passing offset | No |

## Presets and manual editing

| Feature | Plan |
|---|---|
| Adaptive presets | Yes |
| Keep Efficiency, Balanced and Performance | Yes |
| Keep all four strengths | Yes |
| Standard as the default strength | Yes |
| Conservative preset memory adjustments | Yes |
| Preview voltage-frequency curves before applying | Yes |
| Guided interactive curve editor | Yes |
| Full individual-point curve editor | Defer |
| Adaptive and Classic curve generation | Yes |
| Conservative curve option | Investigate |
| Optimize existing profiles | Yes |
| Customize presets and Auto-tune results | Yes |
| Compare multiple profiles | Yes |
| Profile verification status | Yes |
| Optional quick stability check | Yes |
| Preserve existing tuning behavior | Essential |
| Automatically modify existing profiles | No |

Classic preserves the original curve behavior. A quick check is a screen for obvious problems and cannot grant full Auto-tune verification. Optimize an existing profile as a separate candidate and keep its source unchanged.
