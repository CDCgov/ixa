# To be run in a new project directory.
# curl -s -f -L https://raw.githubusercontent.com/CDCgov/ixa/main/scripts/setup_new_ixa_project.sh | sh
# or if you want to use a specific branch and not the cargo release
# curl -s -f -L https://raw.githubusercontent.com/CDCgov/ixa/main/scripts/setup_new_ixa_project.sh | sh -s <ixa-branch>
# ixa-branch: optional branch of Ixa to use; omit to install the latest crates.io release

urlencode() {
    local tmp="${1}"
    local encoded=""

    while [ -n "$tmp" ]; do
        rest="${tmp#?}"    # All but the first character of the string
        first="${tmp%"$rest"}"    # Remove $rest, and you're left with the first character
        case "$first" in
            [a-zA-Z0-9.~_-]) encoded="$encoded$first" ;;
            *) encoded="$encoded$(printf '%%%02X' "'$first")" ;;
        esac
        tmp="$rest"
    done
    echo "$encoded"
}

# function to check if last shell command was successful, if not print input message and exit
check_success() {
    if [ $? -ne 0 ]; then
        echo "$1" >&2
        exit 1
    fi
}

# check if cargo is installed
if [ -z "$(command -v cargo)" ]; then
    echo "cargo could not be found, run:"
    echo "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
    exit 1
fi

# check if Cargo.toml does not exist
if [ ! -f "Cargo.toml" ]; then
    echo "Creating Cargo project"
    cargo init
    check_success "Failed to initialize Cargo project"
fi

if [ -z "${1:-}" ]; then
    echo "Setting up new Ixa project with latest crates.io release"
    cargo add ixa
    check_success "Failed to add ixa dependency"

    ixa_version=$(cargo tree -p ixa --depth 0 | awk 'NR == 1 { print $2 }')
    if [ -z "$ixa_version" ]; then
        echo "Failed to determine installed ixa version" >&2
        exit 1
    fi
    ixa_ref="ixa-$ixa_version"
else
    echo "Setting up new Ixa project with branch $1"
    cargo add --git "https://github.com/CDCgov/ixa" ixa --branch "$1"
    check_success "Failed to add ixa dependency from branch $1"
    ixa_ref=$(urlencode "$1")
fi

# add .gitignore from Ixa
curl -s -f -o .gitignore "https://raw.githubusercontent.com/CDCgov/ixa/$ixa_ref/.gitignore"
check_success "Failed to download .gitignore from Ixa"

# add the clippy.toml from Ixa
curl -s -f -o clippy.toml "https://raw.githubusercontent.com/CDCgov/ixa/$ixa_ref/clippy.toml"
check_success "Failed to download clippy.toml from Ixa"

# override main.rs with Ixa basic example
curl -s -f -o src/main.rs "https://raw.githubusercontent.com/CDCgov/ixa/$ixa_ref/examples/basic/main.rs"
check_success "Failed to download main.rs from Ixa"

echo "Project setup complete from $ixa_ref"
echo "Run 'cargo run' to test the example code"
echo "Check out the Ixa documentation for more examples and usage: https://ixa.rs/"
