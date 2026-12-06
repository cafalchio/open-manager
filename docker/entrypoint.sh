#!/bin/sh
# Start the daily scrape cron and the dashboard server.
set -eu

mkdir -p /data

# Cron jobs do not inherit the container environment; snapshot it for the
# scrape job. Values are single-quoted (embedded quotes escaped) so spaces
# and shell metacharacters survive sourcing. The file stays inside the
# container and is root-only.
printenv | sed "s/'/'\\\\''/g; s/^\([^=]*\)=\(.*\)$/export \1='\2'/" > /run/scrape.env
chmod 600 /run/scrape.env

schedule="${SCRAPE_CRON:-0 3 * * *}"
printf '%s root . /run/scrape.env; /usr/local/bin/scrape-job.sh >> /var/log/scrape.log 2>&1\n' \
    "$schedule" > /etc/cron.d/git-analysis
chmod 0644 /etc/cron.d/git-analysis
# UBI ships crond (cronie); Debian ships cron.
if command -v crond > /dev/null 2>&1; then crond; else cron; fi

# First import in the background so a fresh deployment has data immediately
# instead of waiting for the first cron run. Failures only log; server starts.
echo "initial scrape started in background; log: /var/log/scrape.log"
# tee keeps the import visible in `docker logs` and in the log file.
/usr/local/bin/scrape-job.sh 2>&1 | tee -a /var/log/scrape.log &

exec /usr/local/bin/git-analysis
