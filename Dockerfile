# Same Debian release as the runtime so glibc versions match.
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --workspace --bins

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates cron \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /var/spool/cron/crontabs \
    && chown root:crontab /var/spool/cron/crontabs \
    && chmod 1730 /var/spool/cron/crontabs
COPY --from=build /src/target/release/git-analysis /usr/local/bin/git-analysis
COPY --from=build /src/target/release/git-scrapper /usr/local/bin/git-scrapper
COPY docker/entrypoint.sh docker/scrape-job.sh /usr/local/bin/
RUN chmod +x /usr/local/bin/entrypoint.sh /usr/local/bin/scrape-job.sh
ENV DATABASE_DIR=/data/repos
VOLUME /data
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
