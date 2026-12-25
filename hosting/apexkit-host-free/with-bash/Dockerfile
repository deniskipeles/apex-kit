FROM ubuntu:24.04

# Disable interactive prompts during package installation
ENV DEBIAN_FRONTEND=noninteractive

# 1. Install pure-bash and other utilities
RUN apt-get update && apt-get install -y --no-install-recommends \
    curl \
    openssl \
    tar \
    bash \
    jq \
    ca-certificates \
    procps \
    && rm -rf /var/lib/apt/lists/*

# Install the official MinIO Client (mc) and symlink it to "minio-client" for script compatibility
RUN curl -L -o /usr/local/bin/mc https://dl.min.io/client/mc/release/linux-amd64/mc && \
    chmod +x /usr/local/bin/mc && \
    ln -sf /usr/local/bin/mc /usr/local/bin/minio-client

# 2. Add non-root user for security (Koyeb/Render friendly)
# Ubuntu 24.04 pre-creates a user named 'ubuntu' (UID 1000). We delete it first.
RUN userdel -r ubuntu && useradd -m -u 1000 user
USER user
ENV HOME=/home/user
ENV PATH="$HOME/app:$PATH"
WORKDIR $HOME/app

# 3. Download latest ApexKit release from GitHub
ARG VERSION=v0.1.0-beta.4
ARG FLAVOR=perf

RUN echo "Downloading ApexKit ${VERSION} (${FLAVOR})..." && \
    URL="https://github.com/deniskipeles/apex-kit/releases/download/${VERSION}/apexkit-x86_64-unknown-linux-musl-${FLAVOR}.tar.gz" && \
    curl -fL -o apexkit.tar.gz "$URL" && \
    tar -xzf apexkit.tar.gz && \
    chmod +x apexkit && \
    rm apexkit.tar.gz

# 4. Create storage directories
RUN mkdir -p storage/system storage/tenants storage/sandboxes storage/backups

# 5. Copy and prepare the startup script
COPY --chown=user:user start.sh .
RUN chmod +x start.sh

# 6. Start the app via the wrapper script
CMD ["./start.sh"]