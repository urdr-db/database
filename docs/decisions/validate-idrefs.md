# `validate` checks IDREFs only for documents

Taken on 25 Nov 2026 for work package X-05, by Martin's choice.

XML Schema asks that every IDREF in what it validates names an ID in it
(`cvc-id.1`, "Validation Root Valid"), wherever validation starts. XSLT
3.0 (section 25.4) relaxes this for the nodes a stylesheet constructs:
IDs and IDREFs are checked against each other only when the node
validated is a document node. Urdr already did so for XSLT; XQuery's
`validate` checked every validation root.

Now XQuery's `validate`, and the revalidation of trees an update changes
(`declare revalidation strict` or `lax`), follow XSLT's rule too
(`xsd::validate_constructed`): an element validated on its own may hold
IDREFs to IDs outside it. Such an element is usually a fragment on its
way into a larger document, where the IDs it refers to live. A document
node is checked in full.

The XQuery Update test suite expects this in two tests, and no QT3 test
tells the two rules apart. The alternative, XML Schema's rule everywhere,
would have kept those two tests failing as believed wrong.
