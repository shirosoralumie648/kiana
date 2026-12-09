FROM alexgshaw/cancel-async-tasks@sha256:84c7fae6b256dcc56a350790e2a9715eefc7dad662a9d8e8a472363aa71ef18d
USER root
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home --uid 1000 agent && mkdir /workspace && chown agent:agent /workspace
COPY kiana claude codex codex-code-mode-host rg /usr/local/bin/
ENV HOME=/home/agent
WORKDIR /workspace
USER agent
