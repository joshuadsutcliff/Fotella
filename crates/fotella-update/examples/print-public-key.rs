//! Prints the public key compiled into the client, for the release workflow's
//! feed verification. Reading the constant from the build avoids parsing source text.
fn main() {
    println!("{}", fotella_update::PUBLIC_KEY);
}
