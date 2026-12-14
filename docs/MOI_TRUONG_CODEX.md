# Dựng và kiểm chứng từ gốc repo

Dùng Linux x86_64 với Bash, curl, Git, tar và PostgreSQL (cả máy chủ và công cụ dòng lệnh). Chạy các lệnh từ thư mục chứa Cargo.lock. Rust tối thiểu 1.88, CI dùng stable. Việc dựng cần mạng, việc vận hành trong LAN không cần Internet.

Cho phép HTTPS đến github.com, crates.io, static.crates.io, index.crates.io. Nếu cài mới, rustup cần sh.rustup.rs và static.rust-lang.org, tải bản phát hành GitHub có thể chuyển tới release-assets.githubusercontent.com. Dùng kho hệ điều hành đã tin cậy để cài PostgreSQL nếu thiếu.

## Cài công cụ

```bash
set -euo pipefail
if ! command -v rustup >/dev/null; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
  source "${CARGO_HOME:-$HOME/.cargo}/env"
fi
rustup toolchain install stable --profile minimal --component rustfmt,clippy
rustup default stable
cargo install --locked cargo-audit cargo-deny
cargo fetch --locked

tmp=$(mktemp -d)
curl -fsSL https://github.com/gitleaks/gitleaks/releases/download/v8.24.3/gitleaks_8.24.3_linux_x64.tar.gz -o "$tmp/gitleaks.tar.gz"
echo "9991e0b2903da4c8f6122b5c3186448b927a5da4deef1fe45271c3793f4ee29c  $tmp/gitleaks.tar.gz" | sha256sum -c -
tar -xzf "$tmp/gitleaks.tar.gz" -C "$tmp" gitleaks
install -m 755 "$tmp/gitleaks" "${CARGO_HOME:-$HOME/.cargo}/bin/gitleaks"
```

## Kiểm chứng

Chạy trong cùng phiên Bash, dưới tài khoản thường trên máy thử cô lập. Cổng 55432 phải trống. Cụm tạm chỉ nghe loopback và tin cậy kết nối cục bộ. Không dùng thiết lập này trên máy dùng chung hoặc máy vận hành. Test có xóa schema. Chỉ dùng dữ liệu giả.

```bash
set -euo pipefail
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
(
  export PATH="$(pg_config --bindir):$PATH"
  pg=$(mktemp -d)
  initdb -D "$pg/db" -U postgres -A trust -E UTF8 --locale=C
  pg_ctl -D "$pg/db" -l "$pg/server.log" -o "-h 127.0.0.1 -p 55432 -k $pg" -w start
  trap 'pg_ctl -D "$pg/db" -m fast -w stop' EXIT
  createdb -h 127.0.0.1 -p 55432 -U postgres v2_store_test
  createdb -h 127.0.0.1 -p 55432 -U postgres v2_api_test
  export V2_STORE_TEST_URL=postgresql://postgres@127.0.0.1:55432/v2_store_test
  export V2_API_TEST_URL=postgresql://postgres@127.0.0.1:55432/v2_api_test
  # Khóa tổng hợp chỉ dùng cho DB thử tạm này.
  printf -v V2_INTEGRITY_KEY '01%.0s' {1..32}
  export V2_INTEGRITY_KEY
  cargo test --workspace --locked
)
cargo audit
cargo deny check licenses
git rev-parse --is-shallow-repository
gitleaks git --redact=100 --log-opts="--all" .
gitleaks dir --redact=100 .
```

Để quét đủ lịch sử, dùng bản sao đầy đủ mọi nhánh và tag. Nếu lệnh rev-parse trả true, chạy `git fetch --unshallow --tags origin '+refs/heads/*:refs/remotes/origin/*'` trước khi quét. Lệnh git của Gitleaks quét các commit đã tải, lệnh dir kiểm tra cả tệp chưa commit.

Để chạy API thủ công, tạo CSDL thử riêng và vai app/owner theo [KN2](KN2.md).
Nạp `V2_OWNER_DATABASE_URL` và khóa toàn vẹn thử, chạy
`cargo run --locked -p api -- migrate`. Bỏ DSN owner khỏi phiên phục vụ, đặt
`V2_DATABASE_URL` cho vai app và `V2_BIND=127.0.0.1:3100`, rồi chạy
`cargo run --locked -p api`. Từ terminal khác,
`curl -fsS http://127.0.0.1:3100/api/v2/health` phải trả HTTP 200,
`database_ok=true` và `migration_version=30`. Xem [K1](XAC_THUC.md) để khởi tạo quản trị viên.
