# syntax=docker/dockerfile:1.7

FROM rust:1-bookworm AS builder

# Keep compilation bounded on small build hosts. Override with --build-arg.
ARG CARGO_BUILD_JOBS=2

WORKDIR /src
COPY . .

RUN cargo build --release --locked \
    --bin eva \
    --bin eva-d \
    --bin wb \
    --bin eva-evals

# The licences of the third-party packages built into the four programs, for this image's platform.
RUN cargo run -p xtask --locked -- notices --out /src/target/THIRD-PARTY-NOTICES.txt

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        git \
        python3 \
        openssh-client \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 --system eva \
    && useradd --uid 10001 --gid 10001 --system --create-home --home-dir /home/eva --shell /usr/sbin/nologin eva \
    && mkdir -p /data \
    && chown -R 10001:10001 /data /home/eva

COPY --from=builder /src/target/release/eva /usr/local/bin/eva
COPY --from=builder /src/target/release/eva-d /usr/local/bin/eva-d
COPY --from=builder /src/target/release/wb /usr/local/bin/wb
COPY --from=builder /src/target/release/eva-evals /usr/local/bin/eva-evals
COPY --chmod=0755 deploy/docker/entrypoint.sh /usr/local/bin/eva-entrypoint.sh
COPY LICENSE /usr/share/doc/eva/LICENSE
COPY --from=builder /src/target/THIRD-PARTY-NOTICES.txt /usr/share/doc/eva/THIRD-PARTY-NOTICES.txt

ENV EVA_HOME=/data

VOLUME ["/data"]
EXPOSE 4310

USER 10001:10001
WORKDIR /data

# The health check asks the port in EVA_PORT, or 4310 when it is not set. When EVA_PORT is set,
# the entrypoint writes that port to eva.toml, so the two agree.
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${EVA_PORT:-4310}/api/health" >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/eva-entrypoint.sh"]
