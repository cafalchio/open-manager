# GitHub ingestion API reference

The scraper imports issues, pull requests, and discussions for one repository into SQLite.

## API conventions

- Substitute `{owner}`, `{repo}`, and resource identifiers in the REST URLs below. The examples use `IBM/mcp-context-forge`.
- GraphQL: `POST https://api.github.com/graphql` with JSON containing `query` and `variables`. GraphQL paths below describe fields, not separate HTTP endpoints.
- Authenticate server-side with `Authorization: Bearer <TOKEN>`; REST uses `Accept: application/vnd.github+json`. Pin a supported REST API version using `X-GitHub-Api-Version` (see [API versions](https://docs.github.com/en/rest/about-the-rest-api/api-versions)).
- Follow the full REST `Link` URL with `rel="next"`, including any cursor parameters. GraphQL uses `first`, `after`, and `pageInfo { hasNextPage endCursor }`.

## Request examples

### REST with curl

List the first page of open issue records. GitHub includes pull request stubs in this response. The response headers go to stderr so stdout contains only JSON. For subsequent pages, use the full URL marked `rel="next"` in the `Link` header. Entries with a `pull_request` field are pull requests. [GitHub REST pagination](https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api)

```bash
curl --fail-with-body --silent --show-error --dump-header /dev/stderr \
  -H 'Accept: application/vnd.github+json' \
  -H 'X-GitHub-Api-Version: 2022-11-28' \
  'https://api.github.com/repos/IBM/mcp-context-forge/issues?state=open&per_page=100'
```

### Rust scraper

The default repository is `IBM/mcp-context-forge`. With `GITHUB_TOKEN` unset or blank, the scraper fetches public issues and pull requests. Set a token with read access to scrape a private repository or include Discussions.

```bash
cargo run -p git-scrapper
```

To scrape another repository, use `cargo run -p git-scrapper -- OWNER REPO`. The scraper writes timestamped progress and error logs to standard error.

The default database is `repos/<owner>/<repo>.db`. Set `DATABASE_PATH` to use another file. The first run imports the repository's full history for the enabled feeds. Existing databases backfill PR history on the first run without a PR checkpoint. The dashboard marks newcomer and return counts as provisional until that pass completes.

Later runs automatically fetch updates since the previous successful run started. GitHub filters issues by date. Pull requests and discussions are fetched in update order and resume from their respective checkpoints. The scraper advances the checkpoints after the requested feeds succeed. The discussions checkpoint lets discussions catch up when a token is available again.

Each feed has its own table keyed by GitHub ID. The scraper also stores repository metadata and milestones attached to imported issues for the dashboard. Disabled repository features are skipped.

Authenticated runs backfill feedback for each contributor's earliest imported PR in the repository. The scraper checks submitted reviews, PR conversation comments, and inline review comments. It persists the first human review and response timestamps after all three feeds finish for that PR. Feedback is checked again when the PR changes or when it remains open without a review or response. The dashboard identifies first observed contributors from the imported PR history and reports feedback coverage for the selected cohort.

### GraphQL with curl

Set `GITHUB_TOKEN` before running this request. Supply the returned `endCursor` as `variables.cursor` when `hasNextPage` is true. Check the response's `errors` field even when HTTP status is 200.

```bash
curl --fail-with-body --silent --show-error \
  -H "Authorization: Bearer ${GITHUB_TOKEN:?set GITHUB_TOKEN}" \
  -H 'Content-Type: application/json' \
  --data-binary @- 'https://api.github.com/graphql' <<'JSON'
{
  "query": "query ($owner: String!, $repo: String!, $cursor: String) { repository(owner: $owner, name: $repo) { discussions(first: 10, after: $cursor) { nodes { number title url } pageInfo { hasNextPage endCursor } } } }",
  "variables": {"owner": "IBM", "repo": "mcp-context-forge", "cursor": null}
}
JSON
```

## Active SQLite tables

| Table | Source or purpose |
|---|---|
| `repositories` | Repository metadata from `GET /repos/{owner}/{repo}` |
| `github_issues` | Issue records from `GET /repos/{owner}/{repo}/issues` |
| `milestones` | Milestones embedded in issue records |
| `pull_requests` | Pull request records from `GET /repos/{owner}/{repo}/pulls` |
| `pull_request_feedback` | First review and human response timestamps for first-observed PRs |
| `discussions` | GraphQL discussion records, including the accepted answer and the first page of comments |
| `repository_sync` | Successful run timestamps and incremental sync checkpoints |
| `repository_backlog` | Open-issue snapshots used by the dashboard |

## Generate Rust models from OpenAPI

Download or copy the bundled GitHub.com REST OpenAPI description to `github-openapi.json`. Use a pinned spec revision and generator version for reproducible output. [GitHub OpenAPI description](https://github.com/github/rest-api-description/tree/main/descriptions/api.github.com)

```bash
openapi-generator-cli generate \
  -i github-openapi.json \
  -g rust \
  --global-property models=issue,modelDocs=false,modelTests=false \
  -o /tmp/github-rust-models
```

The command selects the `issue` schema. If the generated type references other models, include their schema names as colon-separated entries in `models=` or generate all models with `--global-property models,modelDocs=false,modelTests=false`. Use generated structs for GitHub payloads and keep the conversion to the SQLite `Issue` model in application code. The list endpoint's JSON body is an array of issue objects. [OpenAPI Generator global properties](https://openapi-generator.tech/docs/globals/)
