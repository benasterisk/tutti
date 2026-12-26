#!/bin/bash
# Installation (safe to run again) of the Tutti website services on Unraid.
# Run ON the server:  bash /mnt/disk2/appdata/tutti-site/install.sh
set -euo pipefail
D=/mnt/disk2/appdata/tutti-site
S=/mnt/disk2/appdata/stemtube-site          # the mail settings and Umami come from there
cd "$D"
umask 077
rand() { head -c 64 /dev/urandom | od -An -tx1 | tr -d ' \n' | cut -c1-"$1"; }
get() { sed -n "s/^$2=//p" "$1" | head -1; }
sed_esc() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }

if [ ! -f .env ]; then
    cat > .env <<ENV
# Tutti website stack. Created by install.sh on $(date +%F). Keep private.
SITE_DOMAIN=tutti.openmindlab.fr
ISSO_ADMIN_PASSWORD=$(rand 24)
ISSO_HASH_SALT=$(rand 32)
ENV
    echo "created .env"
fi

# Same sending account and same mailbox as the StemTube website; only the sender's name differs.
sed -e 's/^SENDER=StemTube website/SENDER=Tutti website/' -e 's/StemTube/Tutti/g' "$S/mail.env" > mail.env
[ -f "$S/mail.secret" ] && cp "$S/mail.secret" mail.secret
chmod 600 .env mail.env mail.secret 2>/dev/null || true

mkdir -p isso/config isso/db mailer
cp "$S/mailer/zz-mailer.ini" mailer/zz-mailer.ini
# The Isso configuration: StemTube's template, with this site's name, addresses and port.
sed -e 's/^name = stemtube/name = tutti/' -e 's|public-endpoint = http://192.168.1.253:8092|public-endpoint = http://192.168.1.253:8093|' \
    -e '/^host =/,/^max-age/{/192\.168\.1\.253/d}' -e 's|^\(    https://@SITE_DOMAIN@\)$|\1\n    http://192.168.1.253:8093|' \
    -e 's/"StemTube reviews"/"Tutti reviews"/' -e 's/StemTube/Tutti/g' -e 's/stemtube-site/tutti-site/g' "$S/isso/isso.cfg.tpl" > isso/isso.cfg.tpl
pass=; [ -f mail.secret ] && pass=$(cat mail.secret)
notify=stdout; [ -n "$pass" ] && notify=smtp
sed -e "s|@SITE_DOMAIN@|$(get .env SITE_DOMAIN)|g" -e "s|@ADMIN_PASSWORD@|$(get .env ISSO_ADMIN_PASSWORD)|g" \
    -e "s|@HASH_SALT@|$(get .env ISSO_HASH_SALT)|g" -e "s|@NOTIFY@|$notify|g" \
    -e "s|@SMTP_HOST@|$(get mail.env SMTP_HOST)|g" -e "s|@SMTP_PORT@|$(get mail.env SMTP_PORT)|g" \
    -e "s|@SMTP_USER@|$(sed_esc "$(get mail.env SMTP_USER)")|g" -e "s|@SMTP_PASSWORD@|$(sed_esc "$pass")|g" \
    -e "s|@MAIL_TO@|$(get mail.env MAIL_TO)|g" isso/isso.cfg.tpl > isso/config/isso.cfg
chmod 600 isso/config/isso.cfg

docker network inspect edge >/dev/null
docker network inspect stemtube-site_out >/dev/null
docker compose up -d

# The visit counter: a second website in StemTube's Umami, owned by the same account.
SQL="docker exec stemtube-site-db psql -U umami -d umami -At"
ID=$($SQL -c "select website_id from website where domain = 'tutti.openmindlab.fr' and deleted_at is null limit 1")
if [ -z "$ID" ]; then
    ID=$($SQL -c "insert into website (website_id, name, domain, user_id, created_by, created_at) select gen_random_uuid(), 'Tutti website', 'tutti.openmindlab.fr', user_id, created_by, now() from website where domain = 'stemtube.openmindlab.fr' limit 1 returning website_id" | head -1)
    echo "added the Tutti website to Umami"
fi
printf '%s\n' "$ID" > umami-website-id
chmod 644 umami-website-id

cat > identifiants.txt <<TXT
Site de Tutti (https://tutti.openmindlab.fr)
Moderation des avis (reseau local) : http://192.168.1.253:8093/admin/
  mot de passe : ligne ISSO_ADMIN_PASSWORD de $D/.env
Statistiques (reseau local) : http://192.168.1.253:8091  (le meme Umami que StemTube, site "Tutti website")
TXT
chmod 600 identifiants.txt

P=/boot/config/plugins/compose.manager/projects/tutti-site
if [ -d /boot/config/plugins/compose.manager/projects ] && [ ! -d "$P" ]; then
    mkdir -p "$P"
    printf '%s' "/mnt/user/appdata/tutti-site" > "$P/indirect"
    printf '%s' "tutti-site" > "$P/name"
    echo "registered in compose.manager"
fi
docker compose ps --format 'table {{.Name}}\t{{.Status}}'
echo "umami website id: $ID"
