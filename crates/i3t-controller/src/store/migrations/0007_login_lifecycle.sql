-- 将浏览器里的决定时间和申请结束时间分开。旧版取消、收回时会覆盖 decided_at，
-- 只能还原结束时间。0006 升级时直接收回的批准没有授权快照，原决定时间仍在，结束时间未知。
ALTER TABLE login_requests ADD COLUMN ended_at BIGINT;
UPDATE login_requests SET ended_at = decided_at, decided_at = NULL
WHERE state = '"cancelled"' OR (state = '"withdrawn"' AND target IS NOT NULL);
UPDATE login_requests SET ended_at = decided_at WHERE state = '"denied"';
UPDATE login_requests SET ended_at = joined_at WHERE state = '"joined"';
UPDATE login_requests SET ended_at = expires_at WHERE state = '"expired"';

-- 按时间统计待批申请、清理历史，避免扫描整个月的记录。
CREATE INDEX login_requests_waiting ON login_requests(expires_at) WHERE state = '"pending"';
CREATE INDEX login_requests_retention ON login_requests(COALESCE(ended_at, expires_at));
