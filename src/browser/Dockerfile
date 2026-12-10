FROM debian:trixie-slim
ARG PACKAGE_WEEK
ARG BROWSER_PACKAGES
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates ${BROWSER_PACKAGES} fonts-dejavu fonts-liberation openbox socat \
    tigervnc-standalone-server x11-utils xauth xfonts-base \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home browser
USER browser
WORKDIR /home/browser
ENV HOME=/home/browser
