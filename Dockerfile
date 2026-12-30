# AINoto 이미지 — SQLite 빌드라 DB 컨테이너가 필요 없다.
# .env·DB·업로드 파일은 모두 /data 볼륨에 남는다.
FROM rust:1.94-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --no-default-features --features sqlite --bins

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --no-create-home ainoto \
    && install -d -o ainoto -g ainoto -m 700 /data
COPY --from=build /src/target/release/ainoto /src/target/release/ainoto-install /src/target/release/ainoto-restore /usr/local/bin/
COPY deploy/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
# 환경 변수가 .env 보다 우선한다. .env 를 고쳐도 컨테이너 밖에서 접속할 수 있게 고정한다
ENV APP_HOST=0.0.0.0 APP_PORT=3000
USER ainoto
WORKDIR /data
VOLUME /data
EXPOSE 3000
ENTRYPOINT ["docker-entrypoint.sh"]
