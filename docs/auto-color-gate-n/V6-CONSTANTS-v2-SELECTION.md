# Render v6 constants v2: invariants and selection rule (2026-11-17)

Committed before the constants v2 grid runs. Source: advisor ruling (Fable, proxy route,
2026-11-17, third call) and the diagnostics in logs-r4/v6-diag/ (A, B, C).

## Label
Every result from constants v2 is "in-sample: all 5 eligible photos seen; constants v2 selected
after held-out exposure; held-out 0". Never "held-out 1/1".

## Closed routes (evidence: logs-r4/v6-diag/)
- Radius >= 0.05 (support 0.40): channel-order flips versus the input on k004, k016, k043
  (Picasa does not flip them). Overshoot. Closed.
- Unquantised start white (U1, U2) at radius 0.03: U2 fixes q02 but moves n02 (blue sky) 8.89 from
  Picasa and five region photos 4 to 9.9. U1 fixes nothing. Closed.
- q05: oracle reaches Q5 (0.13/1/1). Refinement is skipped because support at the start white is
  0.142 < 0.40. The open route is the minimum-support constant.

## N1b (replaces N1 on the 16 region photos for v6)
Per region photo, on the ROI, all of:
1. spread(mean) of v6 <= max(spread(mean) of Picasa + 0.5, spread(mean) of v5).
2. No channel-order flip versus the input unless Picasa's export has the same flip.
3. Max per-channel |v6 - Picasa| (mean, p05, p95) <= Picasa ROI cast (spread(mean) of P) + 2.0.

## Grid
Radius fixed at 0.03, start white unchanged (Picasa's quantised white), iteration cap 24.
Minimum support in {0.40, 0.30, 0.20, 0.15, 0.10, 0.05}.

## Selection
Inputs: Q5 on q01..q05, test1 (blue within 5.0 of Picasa), rgbgrey exact, N1b on the 16 region
photos. Negative controls are NOT inputs.
Among cells that pass test1, rgbgrey and N1b 16/16, take the most Q5 passes. Ties: the higher
minimum support (the more conservative). Commit the chosen value ("v6 constants v2 frozen").

## After the freeze
Run the 15 colour negatives and the pale-band negatives once, as pass/fail (NEGATIVE-CONTROLS-v1,
v2, BAND-v1 pass conditions). On any failure, move only toward a higher minimum support and label
the result a third iteration.
