# CI build image: Ubuntu 24.04 (what the runners use) with the GStreamer build
# and runtime packages, UxPlay's build dependencies, and Rust (stable plus the
# MSRV) already installed, so a job does not spend minutes in apt.
#
#   docker build -t open-play-ci -f docker/ci/Dockerfile .
#
# The package lists live in docker/ci/packages.txt and extra-packages.txt; the
# build context must be the repository root.
FROM ubuntu:24.04

ARG DEBIAN_FRONTEND=noninteractive
# Keep in step with the MSRV job in ci.yml (1.88.0).
ARG MSRV=1.88.0

COPY docker/ci/packages.txt docker/ci/extra-packages.txt /tmp/pkgs/
RUN set -eux; \
    apt-get update; \
    grep -hv -e '^[[:space:]]*#' -e '^[[:space:]]*$' /tmp/pkgs/packages.txt /tmp/pkgs/extra-packages.txt \
      | xargs apt-get install -y --no-install-recommends; \
    rm -rf /var/lib/apt/lists/* /tmp/pkgs

# Fail the image build, not a later cast, if the plugins the WebRTC test needs are absent.
RUN gst-inspect-1.0 nice >/dev/null && gst-inspect-1.0 webrtcbin >/dev/null

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH
RUN set -eux; \
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain stable -c rustfmt -c clippy; \
    rustup toolchain install "$MSRV" --profile minimal; \
    chmod -R a+rwX "$RUSTUP_HOME" "$CARGO_HOME"; \
    cargo --version; rustc +"$MSRV" --version

WORKDIR /work
