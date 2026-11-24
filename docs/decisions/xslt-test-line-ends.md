# XSLT runner reads expected files with LF line ends

Taken on 24 Nov 2026 by Martin, for work package X-04.

Some expected files of `assert-serialization` in the XSLT 3.0 test suite
were written with CRLF (Windows) line ends, which the serializer never
writes for a newline. The XSLT runner turns CRLF into LF in those files
before comparing. Nothing else is loosened, and the suite's catalog and
files are not edited. Four `output` tests (`output-0303`, `-0305`,
`-0306`, `-0309`) pass with it. See `docs/testing/xslt30.md`.

Other option considered: leave the runner as it was, and record the four
tests as line-end mismatches.
