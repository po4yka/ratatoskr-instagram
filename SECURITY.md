# Security Policy for Ratatoskr Instagram

Report vulnerabilities privately. Do not publish access tokens, private media, user exports, screenshots, account identifiers, or production provider responses.

Security review is required for capture URLs, captured texts, any request to a provider, private content, media download, Data Export parsing, archive limits, external references, deletion, and logging.

Baseline: no server-side password/cookie/session automation; no request to Instagram or Meta, and no provider credential; explicit user capture; validate URLs and archives; bound bytes/files/decompression/time; treat captions/media metadata as hostile; owner-authorize all data; preserve provenance and uncertainty; never bypass provider privacy controls.
