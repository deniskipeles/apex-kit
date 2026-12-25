FROM ubuntu:24.04

# Disable interactive prompts during package installation
ENV DEBIAN_FRONTEND=noninteractive

# 1. Install dependencies
# We include python3-venv on Ubuntu to support virtual environments natively,
# and msmtp-mta to auto-create the standard sendmail symlink.
RUN apt-get update && apt-get install -y --no-install-recommends \
    curl \
    jq \
    msmtp \
    msmtp-mta \
    ca-certificates \
    tar \
    python3 \
    python3-pip \
    python3-venv \
    bash \
    procps \
    && rm -rf /var/lib/apt/lists/*

# 2. Create non-root user (Required for Hugging Face, safe for Render/Koyeb)
# Ubuntu 24.04 pre-creates a user named 'ubuntu' (UID 1000). We delete it first.
RUN userdel -r ubuntu && useradd -m -u 1000 user
USER user
ENV HOME=/home/user
WORKDIR $HOME/app

# 3. Set up Python environment
RUN python3 -m venv $HOME/venv
ENV PATH="$HOME/app:$HOME/venv/bin:$PATH"
RUN pip install --no-cache-dir flask boto3

# 4. Download latest ApexKit release from GitHub (using the native glibc binary)
ARG VERSION=v0.1.0-beta.4
ARG FLAVOR=perf

RUN echo "Downloading ApexKit ${VERSION} (${FLAVOR})..." && \
    URL="https://github.com/deniskipeles/apex-kit/releases/download/${VERSION}/apexkit-x86_64-unknown-linux-musl-${FLAVOR}.tar.gz" && \
    curl -fL -o apexkit.tar.gz "$URL" && \
    tar -xzf apexkit.tar.gz && \
    chmod +x apexkit && \
    rm apexkit.tar.gz

# 5. Create storage directories
RUN mkdir -p storage/system storage/tenants storage/sandboxes storage/backups

# 6. Copy host-free wrapper scripts
COPY --chown=user:user backup.py .
COPY --chown=user:user start.sh .
RUN chmod +x start.sh

# 7. Start
CMD ["./start.sh"]