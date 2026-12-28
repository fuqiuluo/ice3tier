---
title: The globe and the city database
description: Where node locations come from, and how to install the city database.
---

"Topology → Globe" draws the nodes on a globe. The controller looks the location up from the public address a node connects from; it does not ask the node, and sends the address to no one. A node that connects through a VPN or a proxy is drawn where the exit is.

The address database built into the controller goes down to the country or region, and nodes are drawn at the country's centre. For cities, open "Settings → About → City database" and choose "Download and install": the controller downloads IP to City Lite from [DB-IP](https://db-ip.com) (about 60 MB) into `geo/downloaded/` in its data directory (about 120 MB). It takes effect at once, without a restart. It does not update itself; DB-IP publishes a new one every month, and "Update" fetches it. "Remove" deletes it, and locations go back to the country, or to the database you put into `geo/` yourself (see below).

If the server cannot reach `download.db-ip.com`, download the MMDB file from <https://db-ip.com/db/download/ip-to-city-lite> on another computer, copy it over, and put it into `geo/` in the data directory while the controller is stopped:

```sh
# Docker
docker compose stop controller
gunzip -c dbip-city-lite-2026-12.mmdb.gz | docker compose run --rm -T --entrypoint sh controller \
  -c 'mkdir -p /data/geo && cat > /data/geo/dbip-city-lite.mmdb'
docker compose start controller

# Install script
sudo systemctl stop i3t-controller
sudo -u i3t-controller mkdir -p /var/lib/i3t-controller/geo
gunzip -c dbip-city-lite-2026-12.mmdb.gz \
  | sudo -u i3t-controller tee /var/lib/i3t-controller/geo/dbip-city-lite.mmdb >/dev/null
sudo systemctl start i3t-controller
```

City-level MMDB files from others work too if their records have `location.latitude` and `location.longitude`, as GeoLite2 City does. With several files in place, a downloaded one included, the one built last is used.

"Update" and "Remove" only touch the downloaded database in `geo/downloaded/`. The controller never changes or deletes files placed directly in `geo/`; to replace or delete one, stop the controller and do it on the server.
