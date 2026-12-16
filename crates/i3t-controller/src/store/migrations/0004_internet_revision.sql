-- 公司出口的授权按节点独立记版本，和普通组网的版本各走各的：端点、ACL、在线状态的变动不算一次新的授权。
-- 内容每变一次加一，撤回最后一项授权后版本保留，摘要为空。
ALTER TABLE nodes
    ADD COLUMN internet_revision BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN internet_digest BYTEA;

-- 给每个节点签发过的每一版。节点重连时报它确认过的那一版：是本 controller 签发的、却不在这张表里，
-- 说明数据库被恢复到了旧的备份。不清理：一个节点的行数就是它的授权内容变过的次数。
CREATE TABLE internet_tips (
    node_id  BIGINT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    revision BIGINT NOT NULL,
    digest   BYTEA,
    PRIMARY KEY (node_id, revision)
);

-- exit_epoch：授权的代数，写在每个版本号的高位。管理员每确认一次恢复加一，所以确认之前签发的版本都比之后的小。
-- exit_hold：发现数据库比节点见过的旧之后，整个网络的出口授权停发，直到管理员核对并确认。记着是哪个节点、什么时候报的。
ALTER TABLE networks
    ADD COLUMN exit_epoch BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN exit_hold JSONB;
