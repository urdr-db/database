# Lemma lists

Word lists of the full-text lemmatizer (work package FT-07, decisions 21
and `lemma-lists`). Each line is a lemma, a tab, and the word forms that
have it, separated by spaces, in lower case.

| File | Language | Built from | License |
| --- | --- | --- | --- |
| `cs.tsv` | Czech | Universal Dependencies [UD_Czech-CAC](https://github.com/UniversalDependencies/UD_Czech-CAC) (train, dev), [UD_Czech-CLTT](https://github.com/UniversalDependencies/UD_Czech-CLTT) (train, dev), [UD_Czech-Poetry](https://github.com/UniversalDependencies/UD_Czech-Poetry) | CC BY-SA 4.0 |
| `la.tsv` | Latin | Universal Dependencies [UD_Latin-LLCT](https://github.com/UniversalDependencies/UD_Latin-LLCT) (train, dev), [UD_Latin-CIRCSE](https://github.com/UniversalDependencies/UD_Latin-CIRCSE) (train, dev) | CC BY-SA 4.0 |
| `cs-extra.tsv` | Czech | Written for Urdr: irregular plurals the treebanks give lemmas of their own (`nebesa` of `nebe`, `lidé` of `člověk`) | MPL-2.0, as Urdr |
| `*-test.tsv` | Czech, Latin | The test parts of UD_Czech-CAC, UD_Czech-PUD, UD_Latin-LLCT and UD_Latin-CIRCSE: `form`, `lemma`, how often | CC BY-SA 4.0 |

The files built from Universal Dependencies are adapted from those
treebanks (forms and lemmas only, lower-cased, words of letters only) and
are shared under the same license, CC BY-SA 4.0
(<https://creativecommons.org/licenses/by-sa/4.0/>). The treebanks'
authors are credited in each treebank's README. Urdr's code is MPL-2.0;
these data files keep their own license.

Rebuild with:

```sh
scripts/fetch-lemma-data.sh /tmp/ud
scripts/lemma-lists.py /tmp/ud
```
