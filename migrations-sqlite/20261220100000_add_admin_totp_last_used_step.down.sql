-- Migration DOWN: admin_totp.last_used_step
ALTER TABLE admin_totp DROP COLUMN last_used_step;
