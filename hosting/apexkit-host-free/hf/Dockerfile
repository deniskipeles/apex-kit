FROM ubuntu:24.04

# Disable interactive prompts during package installation
ENV DEBIAN_FRONTEND=noninteractive

# 1. Install dependencies (using msmtp-mta to auto-create the sendmail symlink)
RUN apt-get update && apt-get install -y --no-install-recommends \
    curl \
    jq \
    msmtp \
    msmtp-mta \
    ca-certificates \
    tar \
    rsync \
    bash \
    procps \
    && rm -rf /var/lib/apt/lists/*

# 2. Delete the pre-created 'ubuntu' user (UID 1000) and create your custom 'user' (UID 1000)
RUN userdel -r ubuntu && useradd -m -u 1000 user

WORKDIR /app

# 3. Download & Extract ApexKit Binary
# gnu, not musl: only the default-feature build carries the ONNX perf engine.
# It needs the runner glibc pinned in build.yml (ubuntu-24.04), not ubuntu-latest.
ARG VERSION=v0.1.0-beta.5
ARG FLAVOR=perf

RUN echo "Downloading ApexKit ${VERSION} (${FLAVOR})..." && \
    URL="https://github.com/deniskipeles/apex-kit/releases/download/${VERSION}/apexkit-x86_64-unknown-linux-gnu-${FLAVOR}.tar.gz" && \
    echo "URL: $URL" && \
    curl -fL -o apexkit.tar.gz "$URL" && \
    tar -xzf apexkit.tar.gz && \
    mkdir -p /app/bin && \
    mv apexkit /app/bin/apexkit && \
    chmod +x /app/bin/apexkit && \
    ln -sf /app/bin/apexkit /usr/local/bin/apexkit && \
    rm apexkit.tar.gz

# 4. Setup directories
# /app/storage is the fast ephemeral NVMe
# /data/storage is the mounted persistent storage provided by HF
# The binary lives in /app/bin because /admin/system/upgrade stages the new build
# next to the running executable and renames it over the top; /usr/local/bin is
# root-owned, so the swap would fail with EACCES for user 1000.
RUN mkdir -p /app/storage /data/storage && \
    chown -R user:user /app /data

# 5. Copy and prepare the entrypoint script
COPY --chown=user:user entrypoint.sh /app/entrypoint.sh
RUN chmod +x /app/entrypoint.sh

# 6. Switch to the non-root user
USER user

# Hugging Face exposes port 7860 by default
ENV PORT=7860

# 7. Start via the sync manager script
ENTRYPOINT ["/app/entrypoint.sh"]