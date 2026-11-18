# Q5 eligibility rule v1, amendment 1 (2026-11-17)

Committed before any render version 6 measurement. Source: advisor ruling (Fable, proxy route,
2026-11-17), second call. The eligibility thresholds in Q5-ELIGIBILITY-v1.md do not change.

## Changes
1. Set size. The ">= 10 new photos" clause is replaced. Q5 is evaluated on every eligible photo
   that exists, and the report states n. The owner's instruction ("real photos that exist")
   outranks the earlier count. The thresholds are not loosened to raise n.
2. "Both fail" end state. The clause "Both fail: report it with evidence" is withdrawn as an end
   state. The route is a new render version 6 for new Auto Color edits. Versions 3, 4 and 5 stay
   byte-stable (hash test).
3. Data split. q01..q04 (JPEG scan pass 1) and the 16 region photos are development data. Photos
   from scan pass 2 (HEIC, RAW, camera PNG) get eligibility only. No Auto Color output is
   computed on them until the v6 constants are committed. They are the held-out set. If pass 2
   yields none, the v6 result is labelled in-sample.
4. All three owner checks (test1 blue within 5.0 of Picasa, rgbgrey exact, Q5) are evaluated on v6.
5. Negative controls. At least 10 photos whose dominant region is legitimately coloured
   (foliage, sky, sunset, skin, warm interior), chosen by an input-only rule frozen before v6 is
   measured on them. v6 must stay within 5.0 per channel (ROI and whole-image means) of
   Picasa's export.
6. Merge. If Q5 fails on v6, main stays held. Only the owner can waive an owner-defined gate.
