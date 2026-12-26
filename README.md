# Bugfield

Game Server Replication for OF (Global).

If you are a player, use [Bugfield Launcher](https://github.com/bugfield-official/launcher): it does everything for you.

## Building and Running

Otherwise, if you want to run your own server, you'll need Rust.

It's also recommended to use [Bugfield Launcher](https://github.com/bugfield-official/launcher) to play easily. The instructions below are written for Linux users, but it should work similarly for Windows.

### 1. Clone the Repository

The steps clone into your home directory. You can clone somewhere else if required.

```sh
git clone https://github.com/bugfield-official/bugfield ~/Bugfield
cd ~/Bugfield
```

If you want to use OF build, switch the branch to `archive`:

```sh
git checkout archive
```

### 2. Build it

```sh
cargo build --release
```

It might take some time depending on your PC. Once finished, go to step 3.

### 3. Create a certificate

The launcher uses HTTPS to connect, you'll need a certificate. If you already have one, you can use it. Otherwise,

```sh
mkdir -p var/tls
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 365 \
  -subj "/CN=127.0.0.1" -addext "subjectAltName=IP:127.0.0.1" \
  -keyout var/tls/key.pem -out var/tls/cert.pem
```

### 4. Change the settings (optional)

Copy the settings and change the copy:

```sh
cp bugfield.toml bugfield.prod.toml
```

The server uses `bugfield.prod.toml` if it's there, and `bugfield.toml` otherwise.

### 5. Start the server

```sh
target/release/bugfield-server
```

It prints nothing. That's normal. Leave the terminal open.

**To stop it:** press **Ctrl+C** in the terminal.

### 6. Play

In the **launcher**:

1. **Settings** → turn on **Dev Mode** → **Local certificate**: pick `~/Bugfield/var/tls/cert.pem`.
2. Add the server: For local, use `127.0.0.1`
3. **Register**: pick a name and password.
4. **Start**.
