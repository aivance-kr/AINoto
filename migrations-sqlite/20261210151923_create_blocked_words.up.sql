-- 댓글 금칙어 (이슈 #122 후속). 운영 화면에서 추가·삭제한다. 초기값은 기존 코드 상수 5개
CREATE TABLE IF NOT EXISTS blocked_words (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    word VARCHAR(50) COLLATE NOCASE NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_blocked_words_word ON blocked_words (word);

INSERT INTO blocked_words (word) VALUES ('카지노'), ('바카라'), ('대출'), ('텔레그램'), ('성인');
