# Instagram connector implementation plan

1. Scaffold service, config, telemetry, health, errors, and `instagram_archive` schema.
2. Define capability matrix, acquisition, authority, upstream status, and SocialSource contracts.
3. Implement explicit capture intake, URL canonicalization, and idempotency.
4. Take the text of a post from the browser extension and keep its revisions.
5. Publish SocialSource and integrate with Knowledge.
6. Connect a professional account with an encrypted token and its refresh. **Complete against a local fake of Meta.**
7. Read and publish the own posts of a connected account. **Complete against a local fake of Meta.**
8. Implement immutable safe Data Export intake, versioned parser, and completeness report.
9. Add privacy deletion and restartable parser reprocessing tooling. **Complete.**
10. Add separately approved provider writes only after explicit ADR/consent design.

Definition of Done: provenance is truthful, no hidden session access exists, archives are safely parsed, private data authorized, schema/events/tests and the planned workspace capture flow pass.
