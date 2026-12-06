# Deploying with Docker

One container runs the dashboard server and a daily scrape cron job. Each
repository has a SQLite database at `/data/repos/<owner>/<repo>.db`. The
`/data` volume keeps imports across restarts and upgrades.

## Quick start

```sh
cp .env.example .env      # then edit: token and repository at minimum
docker compose up -d --build
```

Open http://localhost:3000. The first scrape starts in the background at boot;
later scrapes run on the cron schedule (default 03:00 UTC daily).

Without Docker Compose:

```sh
docker build -t git-analysis .
docker run -d --name git-analysis -p 3000:3000 \
  -e GITHUB_TOKEN="$GITHUB_TOKEN" \
  -e GITHUB_REPOSITORY=owner/repo,another/other-repo \
  -e CONTRIBUTORS=alice,bob \
  -e PARTNERS=carol:acme,dave \
  -v git-analysis-data:/data \
  git-analysis
```

## Configuration

| Variable | Meaning |
|---|---|
| `GITHUB_TOKEN` | GitHub token used by the scheduled scraper, including for Discussions. |
| `GITHUB_REPOSITORY` | Comma-separated `owner/repo` values. Imports run sequentially. The dashboard defaults to the first configured repository with data and shows the Repository dropdown when at least two repository databases are available. |
| `DATABASE_DIR` | Root of the repository databases. Defaults to `/data/repos` in Docker and `repos` when running the binaries locally. Owner and repository names in database paths are lowercase. |
| `DATABASE_PATH` | Optional path to use a single explicit SQLite file. Set the same value for both binaries when using this mode. |
| `CONTRIBUTORS` | Comma-separated GitHub logins treated as your own team (managed group). |
| `PARTNERS` | Comma-separated logins treated as partner contributors. `login:organization` records the partner organization, e.g. `carol:acme`. |
| `SCRAPE_CRON` | Cron schedule for the scrape job. Default `0 3 * * *` (daily 03:00 UTC). |
| `HEALTH_REPORT_CONFIG` | Optional path to a JSON config file (mount it into the container) for thresholds, categories and extra contributor rows. Env lists above override matching logins in the file. |

### When CONTRIBUTORS / PARTNERS are absent

Groups are inferred from the imported GitHub data: repository owners and members
become managed, other human authors become external, `[bot]` accounts become bots,
and everyone else stays unknown until observed otherwise. Partner organizations
cannot be inferred from GitHub payloads, so without `PARTNERS` no partner group is
reported.

## Operations

- Scrape log: `docker exec git-analysis cat /var/log/scrape.log`
- Force a scrape now: `docker exec git-analysis /usr/local/bin/scrape-job.sh`
- Databases: `/data/repos/<owner>/<repo>.db` inside the `git-analysis-data` volume.
- The cron environment is snapshotted to `/run/scrape.env` (mode 600) at boot,
  because cron does not inherit container env vars. Changing env vars requires a
  container restart to reach the cron job.

## Notes

- The image builds both binaries on `rust:1-slim-bookworm` and runs them on
  `debian:bookworm-slim` with `ca-certificates` and `cron`. Builder and runtime
  share the same Debian release so glibc versions match. TLS uses rustls, so no
  OpenSSL packages are needed. The entrypoint starts `crond` on UBI-based
  variants and `cron` on Debian, so either base works.
- `.env` is excluded from the build context by `.dockerignore`; secrets enter the
  container only at runtime through the environment.
