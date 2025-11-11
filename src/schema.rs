diesel::table! {
    sync (block) {
        block -> BigInt,
    }
}

diesel::table! {
    balances (token_address, holder_address) {
        token_address -> Binary,
        holder_address -> Binary,
        balance -> Binary,
    }
}
