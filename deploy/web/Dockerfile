# The web build of SolidDraft and its server, in one image. Build it from the repository
# root with `docker compose -f deploy/web/compose.yaml build`;
# docs/web.md describes the setup.
#
# The image brings rustup and a C toolchain. The compiler is the one in rust-toolchain.toml.
ARG RUST_VERSION=1.99.0

FROM rust:${RUST_VERSION}-bookworm AS build

WORKDIR /src
COPY rust-toolchain.toml .

# trunk builds the web app. It downloads the matching wasm-bindgen and wasm-opt itself.
# clang and llvm compile the script engine, which is C, to WebAssembly.
ARG TRUNK_VERSION=0.21.14
ARG TRUNK_SHA256=a67f4054b249fe9acc5fabc25de1aebf19783aca3ad6ff64bf34d7da44d0ea20
RUN apt-get update \
 && apt-get install -y --no-install-recommends brotli clang llvm \
 && rm -rf /var/lib/apt/lists/* \
 && rustup toolchain install \
 && rustup target add wasm32-unknown-unknown \
 && curl -sSfL -o /tmp/trunk.tgz \
      "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-x86_64-unknown-linux-musl.tar.gz" \
 && echo "${TRUNK_SHA256}  /tmp/trunk.tgz" | sha256sum -c - \
 && tar xzf /tmp/trunk.tgz -C /usr/local/bin \
 && rm /tmp/trunk.tgz

COPY . .
ARG BUILD_JOBS=4
ENV CARGO_BUILD_JOBS=${BUILD_JOBS}
ARG SOLIDDRAFT_COMMIT=unknown
ENV SOLIDDRAFT_COMMIT=${SOLIDDRAFT_COMMIT}
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p soliddraft-server \
 && cp target/release/soliddraft-server /out-server \
 && cd crates/soliddraft-web \
 && trunk build --release --locked --dist /out/web \
 && for module in /out/web/*.wasm; do \
      brotli --quality=9 --keep "$module" && gzip -9 -n -k "$module" || exit 1; \
    done

FROM debian:bookworm-slim
# CA certificates for the assistant's calls to the model provider.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /out-server /usr/local/bin/soliddraft-server
COPY --from=build /out/web /srv/soliddraft/web
USER nobody
EXPOSE 8766
ENV SOLIDDRAFT_NO_KEYCHAIN=1
# The commit the image was built from: GET /version reports it and image inspection reads the
# label. The build stage also embeds it in the browser's feedback metadata.
ARG SOLIDDRAFT_COMMIT=
LABEL org.opencontainers.image.revision=${SOLIDDRAFT_COMMIT}
ENV SOLIDDRAFT_COMMIT=${SOLIDDRAFT_COMMIT}
CMD ["soliddraft-server", "--listen", "0.0.0.0:8766", "--web", "/srv/soliddraft/web"]
