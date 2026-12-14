#if defined(LARP_WAVE_MATCH)
// WaveSize(32) makes the low mask sufficient. One lane adds the count for each bin.
uint wave_bin_count(uint bin)
{
    uint mask = WaveMatch(bin).x;
    return bin != 65535u && firstbitlow(mask) == WaveGetLaneIndex() ? countbits(mask) : 0u;
}
#endif
