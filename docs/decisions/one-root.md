# A stored document keeps exactly one root element

Decided by Martin on 29 Dec 2026: an update query that would leave a stored document without exactly one root element is refused, and nothing is saved.

**Before.** XQuery Update works on trees, and a tree may have no element at its top, or several. So `delete node /r` saved an empty document, and an element inserted beside the root saved one with two. Neither is an XML document: exported or backed up as a file, it could not be stored again, and other programs could not read it. Text beside the root failed with `urdr:STOR0001`, which reads as if the disk were damaged.

**Now.** The engine looks at the new version of each stored document before anything is saved. Without exactly one root element, or with text beside it, the query fails with `urdr:DOC0001` and a message that names the document and what is wrong. Comments and processing instructions may stand beside the root, as in any XML file. In a transaction, each query must leave its documents right, not only the last one.

**Copies are free.** What `copy … modify` works on, and any other tree the query makes itself, may have any content, as the specification says.

**Chosen over** allowing it, which keeps to the letter of the specification but lets one careless `delete node` turn a document into something only Urdr can read. A document that was saved so before stays readable, and an update may give it a root again.
