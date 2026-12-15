-- 公司的转发授权按节点独立记版本。恢复旧库后，普通组网的版本可能再次递增到已用过的值，
-- 不能把端点、ACL 或在线状态的变动当作一次新的授权。撤权后保留版本，摘要可为空。
ALTER TABLE nodes
    ADD COLUMN internet_revision BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN internet_digest BYTEA,
    ADD COLUMN gateway_since JSONB NOT NULL DEFAULT '{}',
    ADD COLUMN client_since JSONB NOT NULL DEFAULT '{}',
    ADD COLUMN gateway_policies JSONB NOT NULL DEFAULT '{}';
