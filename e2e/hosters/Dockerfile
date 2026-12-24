# Stands in for DDownload, 1fichier, TMDB, TVmaze and the DLC key service (server.js).
FROM node:26-alpine
RUN apk add --no-cache openssl
WORKDIR /app
COPY certs.sh ./
# /offers: the files on offer, written by the tests.
RUN sh certs.sh && mkdir -m 777 /offers
COPY package.json server.js ./
CMD ["node", "server.js"]
