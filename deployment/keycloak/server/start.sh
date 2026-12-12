#!/bin/sh
set -eu
KC_DB_PASSWORD=$(cat /run/idp/db.password)
export KC_DB_PASSWORD
test -n "$KC_DB_PASSWORD"
exec /opt/keycloak/bin/kc.sh start --optimized
