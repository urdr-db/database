# npm gets the client when a release is published

Taken on 31 Dec 2026 by Martin.

Publishing a release on GitHub starts `.github/workflows/publish-npm.yml`,
which publishes the release's `urdr-client-VERSION.tgz` to npm as
`@urdr/client`. It is the file `release.yml` tested; nothing is built again.
A version with a hyphen goes to npm's `alpha` tag, any other to `latest`.

It uses npm's trusted publishing: npmjs.com names this repository and this
workflow file as the publisher, and GitHub vouches for the run. No npm token
is stored anywhere.

The version goes live at once. Martin chose this over npm's staged
publishing, where each version waits for an approval on npmjs.com:
publishing the GitHub release is already a deliberate step. The cost is that
anyone who can publish a release here, or change the workflow, can publish to
npm, and that a version on npm cannot be replaced, only followed by a newer
one.
