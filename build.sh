cargo build --release -p dora-daemon -p dora-cli

# micromamba activate <env>
cd apis/python/node
maturin develop

