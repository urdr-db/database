# Medieval Latin spelling rules

Taken on 20 Nov 2026, for work package FT-01.

Full-text search brings medieval Latin spelling variants together for all
Latin text by default: `ae` and `oe` become `e`, `j` becomes `i`, `v`
becomes `u`, `y` becomes `i`, and `ti` before a vowel becomes `ci`, so
`caelum` finds `celum` and `ratio` finds `racio`. A collection can turn
the rules off or replace them with its own.

Chosen over rules that are off until a collection turns them on: the
edition projects are medieval and need them without setup, and wider
matches for classical texts are rarely a problem.
