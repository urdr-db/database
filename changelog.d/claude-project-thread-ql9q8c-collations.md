- `urdr-xq-plan`: hosts can define collations under their own URIs with
  `LowerOptions::collations`, each mapped to a URI Urdr knows; the plan
  carries them to the evaluator (P1-05).
- `urdr-collation`: `Collation::with_uri` gives a collation another name
  (P1-05).
- `urdr-qt3-runner`: the suite's `caseblind` collation is the UCA at
  secondary strength (P1-05).
