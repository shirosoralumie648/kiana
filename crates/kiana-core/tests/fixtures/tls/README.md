# HTTP TLS test fixtures

These public test keys are for localhost integration tests. Generate new keys and certificates for any real deployment.

| Files | Purpose |
| --- | --- |
| ca.pem, alt_ca.pem | Independent self-signed CAs |
| server.crt.der, alt_server.crt.der | localhost leaf certificates signed by the respective CAs |
| server.key.der | PKCS#8 private key shared by the two test server certificates |
| client.pem, client.key.pem | Certificate signed by ca.pem and its PKCS#8 private key |
| mismatched_client.key.pem | Server key in PEM form, used to test a mismatched client identity |
| expired_ca.pem | Independent self-signed CA that expired on 2021-01-01 UTC |
| encrypted_client.key.pem | Client key encrypted as PKCS#8 using the fixture passphrase kiana-test |

The signed fixtures use P-256 keys and SHA-256. Their validity interval runs from 2020-01-01 through 2040-01-01 UTC, except for the expired CA.

To regenerate with OpenSSL 3, use a temporary directory for the CSR files, CA signing keys, and CA database.

1. Create one key and CSR for each of the three CAs, the server, and the client with the following command. Use unique CA common names and use localhost for the server CSR.

   ~~~sh
   openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
     -keyout NAME.key -out NAME.csr -subj '/CN=NAME'
   ~~~

2. Set up an OpenSSL CA config with an empty index, starting serial 1000, SHA-256, and a CSR policy that requires commonName. Use these extension sections when signing.

   ~~~ini
   [root]
   basicConstraints = critical,CA:TRUE,pathlen:0
   keyUsage = critical,keyCertSign,cRLSign
   subjectKeyIdentifier = hash

   [server]
   basicConstraints = critical,CA:FALSE
   keyUsage = critical,digitalSignature
   extendedKeyUsage = serverAuth
   subjectAltName = DNS:localhost,IP:127.0.0.1
   subjectKeyIdentifier = hash
   authorityKeyIdentifier = keyid

   [client]
   basicConstraints = critical,CA:FALSE
   keyUsage = critical,digitalSignature
   extendedKeyUsage = clientAuth
   subjectKeyIdentifier = hash
   authorityKeyIdentifier = keyid
   ~~~

3. Self-sign each CA with the root extension section and the appropriate end date. Sign the server CSR with both active CAs and sign the client CSR with ca.pem.

   ~~~sh
   openssl ca -batch -notext -config config.cnf -selfsign -keyfile ca.key \
     -extensions root -startdate 20200101000000Z -enddate 20400101000000Z \
     -in ca.csr -out ca.pem
   openssl ca -batch -notext -config config.cnf -cert ca.pem -keyfile ca.key \
     -extensions server -startdate 20200101000000Z -enddate 20400101000000Z \
     -in server.csr -out server.pem
   ~~~

4. Convert the two server leaves and their key to DER. Copy the server PEM key as mismatched_client.key.pem and the client PEM key as client.key.pem. Make the encrypted client fixture with the last command.

   ~~~sh
   openssl x509 -in server.pem -outform DER -out server.crt.der
   openssl x509 -in alt_server.pem -outform DER -out alt_server.crt.der
   openssl pkcs8 -topk8 -nocrypt -in server.key -outform DER -out server.key.der
   openssl pkcs8 -topk8 -in client.key -out encrypted_client.key.pem \
     -passout pass:kiana-test
   ~~~
