-- 备份恢复后序号可能被再次分配。每次写入独立生成标识，旧草稿不能覆盖恢复后的同号版本。
-- 已有网络也各自获得一个标识，规则及其版本号不变。
ALTER TABLE networks ADD COLUMN split_routes_etag TEXT NOT NULL DEFAULT gen_random_uuid()::text;
