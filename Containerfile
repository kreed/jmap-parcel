# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=cargo-target-${TARGETARCH},target=/src/target,sharing=locked \
    cargo build --release --locked && \
    cp /src/target/release/jmap-parcel /usr/local/bin/jmap-parcel

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /usr/local/bin/jmap-parcel /usr/local/bin/jmap-parcel
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/jmap-parcel"]
