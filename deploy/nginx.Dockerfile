# 前端镜像：构建后台静态资源，交给 Nginx 托管并反代 /api。
# 入口上传上限：deploy/nginx/nginx.conf 的 /api/v1/ client_max_body_size 必须 ≥ 后端 body limit（当前 6m）。

FROM node:22-slim AS builder
WORKDIR /src/admin

COPY admin/package.json admin/package-lock.json ./
RUN npm ci --no-audit --no-fund

COPY admin ./
RUN npm run build

FROM nginx:1.27-alpine
COPY deploy/nginx/nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=builder /src/admin/dist /usr/share/nginx/html
EXPOSE 80
