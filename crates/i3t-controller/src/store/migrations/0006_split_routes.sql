-- 分流规则按网络整表替换。JSON 数组保留次序，空表沿用原有出口模式。
-- 网关消失后仍保留原匹配条件，避免流量落到后面的直连规则。
ALTER TABLE networks ADD COLUMN split_routes JSONB NOT NULL DEFAULT '{"rules":[]}';
