# Release notes

Each release needs two files here, named after its tag. The release workflow
fails without them.

- **`vX.Y.Z.md`**: the GitHub release page. Follow the structure of the
  previous release: a centred headline and download button, an `[!IMPORTANT]`
  note when users must know something before updating, sections with bold
  lead-ins, links to the changelog and the compare view, and the
  `gh attestation verify` command.
- **`vX.Y.Z.update.md`**: the message the in-app update dialog shows. Keep it
  short: one sentence, then up to about seven bullets. The dialog renders only
  paragraphs, `-` bullets, headings, `**bold**` and `` `code` ``; links and
  HTML are shown as plain text.

The full list of changes belongs in `CHANGELOG.md`.
