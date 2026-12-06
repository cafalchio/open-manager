# Git Analysis

A GitHub repository health dashboard for engineering managers. It tracks issues, pull requests, Discussions, and contributor activity.

Run the commands below from the repository root.

## Run the scraper

With Rust and Cargo installed, pass the GitHub owner and repository name as two arguments.

```sh
cargo run -p git-scrapper -- IBM mcp-context-forge
```

Public issues and pull requests can be imported anonymously. To import Discussions or scrape a private repository, set `GITHUB_TOKEN` in your shell before running the command. The first run imports history for the enabled feeds into `repos/<owner>/<repo>.db`. Run the same command again to fetch updates.

## Run the app locally

After running the scraper, start the dashboard from the same directory.

```sh
cargo run -p git-analysis
```

Open [localhost:3000](http://localhost:3000). After a new scrape, use **Refresh data** in the dashboard to reload the imported data.

## Run with Docker

With Docker and Docker Compose installed, create a `.env` file from the example if you don't already have one.

```sh
test -f .env || cp .env.example .env
```

Set `GITHUB_TOKEN` and `GITHUB_REPOSITORY` in `.env`. Use `owner/repo` for one repository or a comma-separated list for several.

```sh
docker compose up -d --build
```

Open [localhost:3000](http://localhost:3000). Docker starts the first scrape in the background and repeats it daily at 03:00 UTC by default. The named volume preserves imported data between runs. See the [Docker guide](docker/README.md) for more configuration options.
