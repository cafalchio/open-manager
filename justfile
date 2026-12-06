# Build or rebuild the dashboard image, then recreate the container so the
# new image and current environment take effect. Token comes from GITHUB_TOKEN
# or GIT_TOKEN in your shell; data persists in the git-analysis-data volume.
docker: build
    docker rm -f git-analysis 2>/dev/null || true
    docker run -d --name git-analysis -p 3000:3000 \
      -e GITHUB_TOKEN="${GITHUB_TOKEN:-${GIT_TOKEN:-}}" \
      -e GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-IBM/mcp-context-forge}" \
      -e CONTRIBUTORS="${CONTRIBUTORS:-}" \
      -e PARTNERS="${PARTNERS:-}" \
      -e SCRAPE_CRON="${SCRAPE_CRON:-0 3 * * *}" \
      -v git-analysis-data:/data \
      git-analysis:latest
    @echo "dashboard: http://localhost:3000 (docker logs -f git-analysis)"

# Build the image only, without touching the running container.
build:
    docker build --secret id=GIT_TOKEN,env=GIT_TOKEN -t git-analysis:latest .

# Follow server and import output.
logs:
    docker logs -f git-analysis

# Force a scrape pass now inside the running container.
scrape:
    docker exec git-analysis /usr/local/bin/scrape-job.sh
