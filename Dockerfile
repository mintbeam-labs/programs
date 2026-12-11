# syntax=docker/dockerfile:1
# check=skip=FromPlatformFlagConstDisallowed
#
# The keeper (`mintbeam-keeper`), release build, for a linux/amd64 server. The platform is
# fixed on purpose: an image built on an arm64 laptop must still run on the server.
#
# No secret is in the image. At run time the keypair file is mounted read-only,
# PYTH_API_KEY and MINTBEAM_DEMAND_TOKEN come from the environment, the RPC URL is
# `--url` or SOLANA_RPC_URL (a keyed URL belongs in the environment, not the arguments),
# and the deployments file is an option. `deployments/` (public addresses) is copied in
# for convenience; mount a newer file and pass its path to override it.
#
#   docker build -t mintbeam-keeper .
#   docker run --rm -e SOLANA_RPC_URL -e PYTH_API_KEY -e MINTBEAM_DEMAND_TOKEN \
#     -v /srv/keeper/keeper.json:/run/keeper/keeper.json:ro mintbeam-keeper \
#     run --keypair /run/keeper/keeper.json \
#     --deployments /opt/mintbeam/deployments/devnet.json --demand-url https://<site>/<path>
#
# The mainnet price publisher is the same image built with the keeper's `mainnet` feature
# (`--build-arg KEEPER_FEATURES=mainnet`); without the argument the build is the devnet
# keeper's, unchanged. See "Publish the majors' prices on mainnet" in the README.
#
# Base images are pinned by tag and digest. The Rust version must match
# rust-toolchain.toml; scripts/test_container.py checks that.

FROM --platform=linux/amd64 rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS build
WORKDIR /src
# Empty: the devnet keeper. `mainnet`: the build whose Feeds id is mainnet's, the only one
# that runs `register-mainnet-majors` and `publish-mainnet-prices`.
ARG KEEPER_FEATURES=""
# Cargo loads every workspace member's manifest, so the program crates and the test
# crates' manifests and sources come along; only the keeper is compiled.
COPY Cargo.toml Cargo.lock ./
COPY idls idls
COPY programs programs
COPY tests tests
COPY keeper keeper
# Cache mounts keep downloaded crates and built dependencies between builds; the binary
# is copied out because the target folder is not part of the image layer. The target cache
# is locked: the devnet keeper and the mainnet publisher share it, and two builds at once
# could otherwise copy out each other's binary between cargo's exit and the `cp`.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --locked --release -p mintbeam_keeper --bin mintbeam-keeper \
        ${KEEPER_FEATURES:+--features "$KEEPER_FEATURES"} \
    && cp target/release/mintbeam-keeper /usr/local/bin/mintbeam-keeper

# Distroless: glibc and libgcc, no shell, no package manager; user `nonroot` (65532).
# TLS roots are compiled into the binary (webpki-roots), so no CA bundle is needed.
FROM --platform=linux/amd64 gcr.io/distroless/cc-debian13:nonroot@sha256:46bae1955087b0be4992274c775bbc94896c664fad4a45c0ab0cbbb6d4cf47ea
COPY --from=build /usr/local/bin/mintbeam-keeper /usr/local/bin/mintbeam-keeper
COPY deployments /opt/mintbeam/deployments
USER nonroot
ENTRYPOINT ["/usr/local/bin/mintbeam-keeper"]
