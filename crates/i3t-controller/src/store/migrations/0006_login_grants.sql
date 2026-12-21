-- 兼容已经运行过 0005 的试用环境。旧申请没有保存批准时的分组，不能用今天的规则补签。
ALTER TABLE login_requests ADD COLUMN target JSONB;
ALTER TABLE login_requests ADD COLUMN issued_at BIGINT;
ALTER TABLE login_requests ADD COLUMN joined_at BIGINT;

UPDATE login_requests AS r
SET state = '"joined"', issued_at = t.created_at, joined_at = t.used_at
FROM enroll_tokens AS t
WHERE r.id = t.login_request AND t.used_at IS NOT NULL;

UPDATE login_requests SET state = '"withdrawn"' WHERE state = '"approved"';
DELETE FROM enroll_tokens WHERE login_request IS NOT NULL AND used_at IS NULL;

-- 令牌被删除后，申请仍然记得已经签发过。每个申请只能关联一张令牌。
CREATE UNIQUE INDEX enroll_tokens_login ON enroll_tokens(login_request) WHERE login_request IS NOT NULL;
CREATE INDEX login_requests_open ON login_requests(public_key, expires_at)
    WHERE state IN ('"pending"', '"approved"', '"issued"');
CREATE UNIQUE INDEX login_requests_granted_key ON login_requests(public_key)
    WHERE state IN ('"approved"', '"issued"');
