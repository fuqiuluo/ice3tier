---
title: 地球视图和城市级地址库
description: 节点的位置从哪里来，怎么装城市级地址库。
---

「拓扑 → 地球」把节点画在地球上。位置是 controller 按节点连上来的公网地址查出来的，不问节点，也不把地址发给别人。经 VPN 或代理连上来的节点，画在出口所在的地方。

controller 自带的地址库只到国家或地区，节点画在国家的中心。要到城市，在「设置 → 关于 → 城市级地址库」里点「下载并安装」：controller 从 [DB-IP](https://db-ip.com) 下载 IP to City Lite（约 60 MB），放进数据目录的 `geo/downloaded/`（约 120 MB）。装上立刻生效，不用重启。它不会自己更新；DB-IP 每月出一份新的，要换时点「更新」。不想要了点「删除」，位置退回到国家；自己往 `geo/` 里放过一份的（见下面），接着用那一份。

服务器连不上 `download.db-ip.com` 时，在别的电脑上从 <https://db-ip.com/db/download/ip-to-city-lite> 下载 MMDB 格式的那一份，拷过去，停下 controller 再放进数据目录的 `geo/`：

```sh
# Docker
docker compose stop controller
gunzip -c dbip-city-lite-2026-12.mmdb.gz | docker compose run --rm -T --entrypoint sh controller \
  -c 'mkdir -p /data/geo && cat > /data/geo/dbip-city-lite.mmdb'
docker compose start controller

# 安装脚本
sudo systemctl stop i3t-controller
sudo -u i3t-controller mkdir -p /var/lib/i3t-controller/geo
gunzip -c dbip-city-lite-2026-12.mmdb.gz \
  | sudo -u i3t-controller tee /var/lib/i3t-controller/geo/dbip-city-lite.mmdb >/dev/null
sudo systemctl start i3t-controller
```

别家的城市级 MMDB 文件，记录里有 `location.latitude` 和 `location.longitude` 的也能用，比如 GeoLite2 City。有几份时用生成日期最晚的那一份，下载来的也算。

「更新」和「删除」只动 `geo/downloaded/` 里下载来的那一份。直接放在 `geo/` 里的，controller 不会改也不会删；要换掉或删掉，先停下 controller，再到服务器上动手。
