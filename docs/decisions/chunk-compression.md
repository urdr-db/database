# Compressing stored documents

Taken on 20 Nov 2026, for work package P1-10, as the first of the space
cuts after compaction.

Each chunk of a stored document is compressed as one LZ4 block before it
is cut into parts, when that makes it smaller. Its directory entry then
also holds the size before compression; chunks that would not shrink keep
the old form, so both kinds sit side by side. The codec is `lz4_flex`
(pure safe Rust, MIT), with checked decoding, so a damaged block is
reported as corruption rather than a panic.

LZ4 was chosen over zstd for its decompression speed and because it
needs no C code. In the 10 MB test dictionary documents drop from 1.23 to
0.57 times the XML size, and lookups that read documents get slightly
faster, since fewer pages are read.
