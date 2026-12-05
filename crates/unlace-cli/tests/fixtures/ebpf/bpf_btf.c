// bpf_btf.c -- eBPF object with BTF only (its DWARF is stripped): two global functions, a pointer parameter whose type BTF types as a union, and a .maps definition.
struct xdp_md {
    unsigned int data;
    unsigned int data_end;
    unsigned int data_meta;
    unsigned int ingress_ifindex;
    unsigned int rx_queue_index;
    unsigned int egress_ifindex;
};

struct pkt_stats {
    unsigned long long packets;
    unsigned long long bytes;
};

union opaque {
    int word;
    long long wide;
};

struct {
    int (*type)[2];
    int (*key_size)[4];
    int (*value_size)[8];
    int (*max_entries)[16];
} counters __attribute__((section(".maps"), used));

static long (*bpf_map_lookup_elem)(void *map, const void *key) = (void *)1;

__attribute__((noinline)) int count_packet(struct xdp_md *ctx, struct pkt_stats *st)
{
    st->packets += 1;
    st->bytes += ctx->data_end - ctx->data;
    return 2;
}

__attribute__((noinline)) void poke(union opaque *slot, unsigned int n)
{
    slot->word = n;
}

__attribute__((section("xdp"), used)) int xdp_prog(struct xdp_md *ctx)
{
    unsigned int key = 0;
    union opaque tag;
    struct pkt_stats *st = (struct pkt_stats *)bpf_map_lookup_elem(&counters, &key);
    if (!st)
        return 0;
    poke(&tag, key);
    return count_packet(ctx, st);
}
