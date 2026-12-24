#!/bin/sh
# A throwaway CA and one certificate for every host name the server answers to.
set -eu
mkdir -p /certs /tls
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=holsdir e2e" \
  -keyout /tls/ca.key -out /certs/ca.pem
openssl req -newkey rsa:2048 -nodes -subj "/CN=hosters" -keyout /tls/key.pem -out /tls/csr.pem
cat > /tls/ext <<EOF
basicConstraints=CA:FALSE
subjectAltName=DNS:ddownload.com,DNS:*.ddownload.com,DNS:1fichier.com,DNS:*.1fichier.com,DNS:api.themoviedb.org,DNS:api.tvmaze.com
EOF
openssl x509 -req -days 3650 -in /tls/csr.pem -CA /certs/ca.pem -CAkey /tls/ca.key \
  -extfile /tls/ext -out /tls/cert.pem
chmod 644 /certs/ca.pem /tls/key.pem
