-- 分流表按网络独立记版本，整表替换时检查读到的版本，避免覆盖其他管理员刚保存的规则。
-- 已有规则从第一版开始，未配置的网络从零开始。以后清空分流表也递增版本。
ALTER TABLE networks ADD COLUMN split_routes_revision BIGINT NOT NULL DEFAULT 0;
UPDATE networks SET split_routes_revision = 1 WHERE jsonb_array_length(split_routes->'rules') > 0;
