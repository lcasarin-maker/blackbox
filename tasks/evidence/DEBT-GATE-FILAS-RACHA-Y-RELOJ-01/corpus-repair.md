# Corpus repair, 2026-11-28.jsonl line 1422

- Original: `~/.local/share/blackbox/samples-backup/2026-11-28.jsonl.orig` (12629245 bytes, copy kept outside the repo
  because it is raw host telemetry; sha256 in `corpus-before.sha256`, both rows).
- Change: line 1422 was a torn record (2496 bytes, starts `{"ts":"2026-11-28T22:55:00`, cut mid-string) with the
  complete 23:09:00 record appended on the same line. The 2496-byte fragment was moved to
  `~/.local/share/blackbox/samples/2026-11-28.jsonl.torn` (ends with a newline; not matched by `*.jsonl`);
  the complete record (4796 bytes) now sits alone on line 1422. Line count 1472 -> 1472; size 12629245 -> 12626749
  (-2496 = the fragment). No other byte changed. Hashes after: `corpus-after.sha256`.
- Script check: the fragment is not valid JSON; the record parses; the fragment started with the 22:55:00 ts.
