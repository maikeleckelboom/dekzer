# Local collection search

SQLite owns catalog publication and search visibility. The quick palette first seeks artist and Track name prefixes through existing B-tree indexes. A dedicated cancellable reader then ranks the current FTS5 postings for Tracks, artists, aliases, releases, playlists and collections. Each stage reads one snapshot. A newer query interrupts or replaces older work. Catalog publication refreshes visible results while preserving the selection by identity.

## Retrieval and relevance

Literal matches lead spelling corrections. An exact primary name leads an ordered multiword prefix, followed by terms in the primary name and then by mixed artist, title and release evidence. Entity type, BM25 and catalog identity settle ties. Structured credits let a remembered performer or album artist constrain the other terms. Release families are grouped before pagination. Search playback uses the same Track ordering.

FTS5 vocabulary tables expose the published terms. For unknown words of four or more characters, the reader seeks a bounded set of plausible spellings. RapidFuzz scores these with a reusable optimal string alignment comparator. Short words, numbers and recognized words keep their spelling. Every query term must have evidence. [SQLite FTS5 vocabulary](https://www.sqlite.org/fts5.html#the_fts5vocab_virtual_table_module) · [RapidFuzz](https://docs.rs/rapidfuzz/0.5.0/rapidfuzz/distance/osa/)

RapidFuzz and strsim agreed on bounded edit distance in the comparison. RapidFuzz scored the real-vocabulary batch faster. Tantivy delivered faster complete retrieval and would require a second publication and recovery path. Nucleo's subsequence matcher found incomplete fragments but missed remembered transpositions. The selected design keeps generic distance scoring in RapidFuzz and music-specific retrieval in the catalog.

## Listening and correction

Ctrl+K opens search. Up and Down select a result, Enter opens it, Shift+Enter plays a Track and Ctrl+Enter opens full results. Opening a Track reveals its row on the disc. Back restores the query, filter, page and selection. Escape returns focus to the workspace.

Organize Artist groups a credited name with an explicitly chosen artist. Separate reverses that relationship. Correct Artist Credit can change a member for selected Tracks or every use of a shared observed credit. An explicit split preserves the names and joining phrase. Undo and redo cover the whole edit. Search similarity never creates an identity link.

The [regression corpus](../../crates/library/src/store/search/cases.json) runs alongside tests of homonyms, collaboration, canonical equivalents, undo, redo and paging.
