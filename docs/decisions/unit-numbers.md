# A full-text unit keeps its number

Taken on 29 Dec 2026, for faster small edits to large documents (issue #633, work package U-11). Martin chose to go all four steps (U-D11); this is how the fourth one works.

**Before.** Postings name a unit (a node such as a dictionary entry) by its number in its document. The numbers were places: first, second, third. An entry put in near the start moved all later ones along by one, so every edit that could change words redid the document's full-text entries, 4 seconds for 20 MB.

**Now.** A unit keeps its number for as long as it is there, and there is room between any two. A number has two parts, like a house number: the *main* part counts the units of a document indexed whole (1, 2, 3 …), and a *part between*, like the letter in 12a, is for units put in later. There are about four thousand million of those between two neighbours. An edit writes the postings of the words its own units had or have, their lines in `ft.units`, and the document's totals. No other unit's postings change.

**Numbers still grow in document order.** Ranking gives units with the same score in document order, and picks the best `n` before it reads any label. Handing each new unit simply the next free number, as the design first said, would cost nothing in room, but then ties would come in the order of editing, or every search would have to read where the tied units are.

**It takes no more space.** Nearly every unit of nearly every document has no part between, and that is written in no bytes. Lists with a part between take a few bytes more, for that unit alone.

**Reading a number must stay cheap.** A search for common words reads one number for every posting it passes. Checking for a part between each time made the slowest phrase and proximity searches about 10% slower at 100 MB (found on 30 Dec 2026). A number of one byte, which nearly all are, is therefore read right in the loop, and so are the other numbers in a postings record. That makes these searches 10 to 15% faster than before this decision.

**When there is no room left**, the document's entries are made again as a whole, as before, which gives every unit a new number. Units added one after another in the same place, upwards or downwards, find room more than 30,000 times. The worst order, each new unit between the last two, runs out after 16. The index says so before anything is written, so that an edit read in parts (decision `edit-reads`) reads the whole document first.

**Only what the units need is read.** The words of a unit follow from its content and from the `xml:lang` of the elements above it. So an edit reads the changed units whole, and for a changed `xml:lang` everything inside that element. A unit that is the whole document is read whole.

**Records may be cut anywhere**, as decision `partial-writes` has it for the other indexes. A document's postings are now found by the word and document their keys start with, never by working out where records begin.

**The check** (decision `index-check`) counts a document's words with the numbers its stored units have, since two sound indexes of one document may number it differently. It still notices a wrong number, because the words filed under it are then those of another unit.

**A rebuild, once.** The index layout version goes to 5, so every full-text index is rebuilt when the new version first opens a database.

**Chosen over** filing postings by label, which needs no numbers but takes six or more bytes where a number takes one or two, and over numbers with gaps (8, 16, 24 …), which make every index larger and run out of room after three units.

**Limit.** Editing packed postings (decision `fulltext-shared-records`) changes records that other documents share. Two transactions that change different documents with a word in common may then conflict, and one retries, as when a packed document is replaced.
