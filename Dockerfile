# Expects the program in dist/docker/<amd64 or arm64>/. See "Docker" in docs/hosting.md.
FROM ubuntu:24.04
# python3 is for your commands. For Node.js or PHP, make your own image FROM this one.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates python3 \
 && rm -rf /var/lib/apt/lists/*
ARG TARGETARCH=amd64
COPY dist/docker/${TARGETARCH}/chizchat-bot /usr/local/bin/chizchat-bot
USER ubuntu
WORKDIR /bot
ENTRYPOINT ["chizchat-bot", "--dir", "/bot"]
CMD ["run"]
