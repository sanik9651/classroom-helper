FROM rust:1-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY static ./static
RUN cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    poppler-utils \
    python3 \
    python3-pil \
    libheif-examples \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/classroom-helper /usr/local/bin/classroom-helper
COPY textbooks ./textbooks

RUN mkdir -p /app/data/attachments /app/data/generated && chmod -R 777 /app

ENV PORT=7860
EXPOSE 7860 8080
CMD ["classroom-helper"]
