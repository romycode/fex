#!/usr/bin/env bash
# Genera la CA, el certificado FTPS (para 127.0.0.1/localhost) y la clave SSH de cliente.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p certs && cd certs
[ -f ca.pem ] || {
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=fex test CA" \
    -keyout ca.key -out ca.pem
  openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout ftp.key -out ftp.csr
  printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n" > ext.cnf
  openssl x509 -req -in ftp.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 3650 \
    -extfile ext.cnf -out ftp.crt
  rm -f ftp.csr ext.cnf
}
[ -f client_ed25519 ] || ssh-keygen -q -t ed25519 -N "" -C fex-test -f client_ed25519
[ -f ssh_host_ed25519_key ] || ssh-keygen -q -t ed25519 -N "" -C fex-sftp-host -f ssh_host_ed25519_key
chmod 600 ssh_host_ed25519_key
echo "Listo: $(pwd)"
