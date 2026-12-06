#!/bin/sh
# One scrape pass over every configured repository. Run by cron and at startup.
set -eu

if [ -z "${GITHUB_TOKEN:-}" ]; then
    echo "GITHUB_TOKEN is not set; skipping scrape (issues, PRs and discussions need auth)." >&2
    exit 0
fi
if [ -z "${GITHUB_REPOSITORY:-}" ]; then
    echo "GITHUB_REPOSITORY is not set; skipping scrape. Use owner/repo, comma-separated for several." >&2
    exit 0
fi

set -f
previous_ifs="$IFS"
IFS=,
set -- $GITHUB_REPOSITORY
IFS="$previous_ifs"
status=0
for entry do
    repo=$(printf '%s' "$entry" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
    [ -n "$repo" ] || continue
    case "$repo" in
        */*) ;;
        *) echo "invalid repository: $repo (expected owner/repo)" >&2; status=1; continue ;;
    esac
    owner="${repo%%/*}"
    name="${repo#*/}"
    echo "scraping $owner/$name"
    if ! /usr/local/bin/git-scrapper "$owner" "$name"; then
        echo "scrape failed for $repo" >&2
        status=1
    fi
done
exit "$status"
