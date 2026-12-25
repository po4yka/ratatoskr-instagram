# Security Policy for Ratatoskr Instagram

Report vulnerabilities privately. Do not publish access tokens, private media, user exports, screenshots, account identifiers, or production provider responses.

Security review is required for the account commands and tokens, capture URLs, captured texts, provider requests, private content, media download, Data Export parsing, archive limits, external references, deletion, and logging.

Baseline: no server-side password/cookie/session automation; least-privilege official API access; explicit user capture; validate URLs and archives; bound bytes/files/decompression/time; treat captions/media metadata as hostile; owner-authorize all data; preserve provenance and uncertainty; never bypass provider privacy controls.

The token of a connected account comes from the standard input of an operator command, is stored
encrypted, and leaves the service only for the official API of Meta. A request URL holds it, so no log or
error names one. An answer is bounded and parsed as hostile input. The service stores no media URL and
downloads no media.
