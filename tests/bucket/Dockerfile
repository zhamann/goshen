FROM alpine:3.25
RUN apk add --no-cache rclone && mkdir -p /srv/copies
CMD ["rclone", "serve", "s3", "--addr", ":9000", "--auth-key", "backups,s3 $ecret", "--dir-cache-time", "0", "/srv"]
