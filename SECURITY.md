# Security

Do not disclose vulnerabilities, API keys, private documents, auth files or workspace backups in public issues.

Report suspected vulnerabilities privately using **Security → Advisories → Report a vulnerability**:

https://github.com/abhikuriyal-pixel/docfoo-cli/security/advisories/new

Include version, operating system, minimal reproduction and impact, with sensitive data removed. If the form is unavailable, request a private contact channel in an issue without exposing vulnerability details.

## Data and execution boundaries

The library is local, but scanning/indexing/querying send content to configured model providers and may incur charges. Status/diagnostics must not display credential values. Prefer the hidden auth prompt or, in the current source, `--key-stdin` over secrets in process arguments/history.

Backups contain private, unencrypted document/chat data, not credentials or native models. Store them securely. Archive validation and staging are defense in depth, not a guarantee that imported document/model content is trustworthy. Avoid sharing unknown collections or custom model URLs without review.

Close the desktop app and external workspace writers before restore or replacement operations. CLI locks cannot coordinate programs that do not honor them. Preserve failed restore journals and only-copy snapshots until recovery succeeds. Never delete recovery files merely to silence an error.

## Downloads

Download DocFoo from the [release page](https://github.com/abhikuriyal-pixel/docfoo-cli/releases/latest). Each archive has a `.sha256` file you can use to check the download. Windows downloads are not code-signed yet.
