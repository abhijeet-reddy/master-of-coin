# Multi-stage Dockerfile for Master of Coin Backend with Frontend Integration
# This Dockerfile builds both the React frontend and Rust backend in a single optimized image
# Build context: . (root directory)

# ============================================================================
# Stage 1: Frontend Builder - Build React/TypeScript/Vite application
# ============================================================================
FROM node:20-alpine AS frontend-builder

WORKDIR /frontend

# Copy frontend package files for dependency installation
COPY frontend/package*.json ./

# Install dependencies using clean install for reproducible builds
RUN npm ci --only=production

# Copy frontend source code
COPY frontend/ ./

# Create .env file with build-time variables and build frontend static files
# Vite embeds VITE_* variables during build (outputs to dist/)
RUN echo "VITE_API_URL=/api/v1" > .env \
    && npm run build

# ============================================================================
# Stage 2: Rust Chef - Prepare dependency recipe
# ============================================================================
FROM rust:slim-bookworm AS chef

WORKDIR /app

# Install build dependencies for Rust and PostgreSQL
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    libpq-dev \
    curl \
    && rm -rf /var/lib/apt/lists/*

# Install cargo-chef via cargo-binstall (pre-compiled binary, much faster than cargo install)
RUN curl -L --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash \
    && cargo binstall cargo-chef --no-confirm

# ============================================================================
# Stage 3: Rust Planner - Analyze dependencies
# ============================================================================
FROM chef AS planner

# Copy all backend files to analyze dependencies
COPY backend/ .

# Generate dependency recipe (like a lock file for cargo-chef)
RUN cargo chef prepare --recipe-path recipe.json

# ============================================================================
# Stage 4: Rust Builder - Build dependencies and application
# ============================================================================
FROM chef AS rust-builder

# Copy the dependency recipe from planner
COPY --from=planner /app/recipe.json recipe.json

# Build dependencies only (cached layer)
# This layer is only rebuilt when dependencies change
RUN cargo chef cook --release --recipe-path recipe.json

# Copy actual source code
COPY backend/src ./src
COPY backend/migrations ./migrations
COPY backend/Cargo.toml backend/Cargo.lock ./

# Build both binaries (API server + worker) and strip debug symbols
RUN cargo build --release --locked --bin master-of-coin-backend --bin worker \
    && strip /app/target/release/master-of-coin-backend /app/target/release/worker

# ============================================================================
# Stage 5: Runtime - Minimal production image
# ============================================================================
FROM debian:bookworm-slim

WORKDIR /app

# Install only runtime dependencies (--no-install-recommends avoids unnecessary packages)
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libpq5 \
    libssl3 \
    wget \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 appuser \
    && useradd -m -u 1000 -g appuser appuser

# Copy compiled binaries and static files with correct ownership (avoids extra chown layer)
COPY --from=rust-builder --chown=appuser:appuser /app/target/release/master-of-coin-backend /app/backend
COPY --from=rust-builder --chown=appuser:appuser /app/target/release/worker /app/worker
COPY --from=frontend-builder --chown=appuser:appuser /frontend/dist /app/static

# Switch to non-root user
USER appuser

# Expose application port
# Note: The application uses SERVER_PORT env var (default: 13153)
EXPOSE 13153

# Version display (issue #83): CI passes the release tag and commit sha as
# build args; promote them to runtime env so the backend can report them on
# /health. Unset (e.g. a plain local `docker build`) leaves them empty and the
# backend falls back to "dev"/"unknown" rather than showing a wrong number.
ARG APP_VERSION
ARG GIT_SHA
ENV APP_VERSION=${APP_VERSION} \
    GIT_SHA=${GIT_SHA}

# Set environment variables with sensible defaults
ENV RUST_LOG=info \
    SERVER_HOST=0.0.0.0 \
    SERVER_PORT=13153

# glibc malloc tuning (#127). The server runs under a 128 MiB cap. By default glibc
# gives each thread its own arena (up to 8 per core) and keeps big freed blocks, such
# as Argon2's 19 MiB working memory, inside them. Two arenas, and blocks of 4 MiB or
# more mmapped (and handed back to the kernel on free), took the read-test plateau
# from 74 MiB to 24 MiB. A deploy can override either variable.
ENV MALLOC_ARENA_MAX=2 \
    MALLOC_MMAP_THRESHOLD_=4194304

# Run the backend binary
CMD ["/app/backend"]
