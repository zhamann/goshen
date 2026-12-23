FROM alpine:3.25
RUN apk add --no-cache busybox-extras mariadb-client mariadb-connector-c postgresql-client redis sqlite
COPY count /count
USER nobody
CMD ["sh", "/count"]
