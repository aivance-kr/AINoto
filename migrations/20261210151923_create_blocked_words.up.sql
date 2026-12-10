-- 댓글 금칙어 (이슈 #122 후속). 운영 화면에서 추가·삭제한다. 초기값은 기존 코드 상수 5개
CREATE TABLE IF NOT EXISTS blocked_words (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    word VARCHAR(50) NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE KEY uq_blocked_words_word (word)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

INSERT INTO blocked_words (word) VALUES ('카지노'), ('바카라'), ('대출'), ('텔레그램'), ('성인');
