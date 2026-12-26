# The production image with Node, Playwright and a browser, so the tests run the shipped binary with
# the shipped tools and can stop, kill and restart it. The binary comes last: `runtime` is the image
# without it, so a code change doesn't install the browser again.
FROM node:26-trixie-slim AS node

# A real video, so MediaInfo has something to read.
FROM alpine:3.23 AS video
RUN apk add --no-cache ffmpeg
RUN ffmpeg -loglevel error -f lavfi -i testsrc=size=1280x720:rate=5 -t 2 -c:v libx264 -pix_fmt yuv420p /video.mkv

FROM runtime
# Node links against libatomic.
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1
COPY --from=node /usr/local/ /usr/local/
WORKDIR /e2e
ENV PLAYWRIGHT_BROWSERS_PATH=/browsers
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund && npx playwright install --with-deps --only-shell chromium
COPY --from=video /video.mkv fixtures/video.mkv
COPY --from=rar . fixtures/rar
COPY --from=holsdir /usr/local/bin/holsdir /usr/local/bin/holsdir
COPY playwright.config.ts live.config.ts ./
COPY support support
COPY tests tests
COPY live live
ENTRYPOINT []
CMD ["npx", "playwright", "test"]
