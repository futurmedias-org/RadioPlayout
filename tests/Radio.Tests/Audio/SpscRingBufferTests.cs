using FluentAssertions;
using Radio.Audio.Buffers;
using Xunit;

namespace Radio.Tests.Audio;

public class SpscRingBufferTests
{
    [Fact]
    public void Capacity_must_be_power_of_two()
    {
        var act = () => new SpscRingBuffer<float>(1000);
        act.Should().Throw<ArgumentException>();
        new SpscRingBuffer<float>(1024).Capacity.Should().Be(1024);
    }

    [Fact]
    public void Write_then_read_preserves_order_across_wraparound()
    {
        var ring = new SpscRingBuffer<int>(8);
        var read = new int[5];
        int next = 0, expected = 0;
        for (int round = 0; round < 50; round++)
        {
            var chunk = Enumerable.Range(next, 5).ToArray();
            ring.TryWrite(chunk).Should().BeTrue();
            next += 5;
            ring.Read(read).Should().Be(5);
            foreach (var v in read) v.Should().Be(expected++);
        }
    }

    [Fact]
    public void Write_is_all_or_nothing_when_full()
    {
        var ring = new SpscRingBuffer<int>(8);
        ring.TryWrite(new int[6]).Should().BeTrue();
        ring.TryWrite(new int[3]).Should().BeFalse();
        ring.Count.Should().Be(6);
        ring.FreeSpace.Should().Be(2);
        ring.TryWrite(new int[2]).Should().BeTrue();
        ring.FreeSpace.Should().Be(0);
    }

    [Fact]
    public void Read_returns_only_what_is_available()
    {
        var ring = new SpscRingBuffer<int>(16);
        ring.TryWrite(new[] { 1, 2, 3 });
        var dst = new int[10];
        ring.Read(dst).Should().Be(3);
        ring.Read(dst).Should().Be(0);
    }

    [Fact]
    public void Concurrent_producer_consumer_never_corrupts_sequence()
    {
        var ring = new SpscRingBuffer<long>(1 << 12);
        const long total = 2_000_000;
        long consumed = 0;
        bool corrupted = false;

        var producer = new Thread(() =>
        {
            var chunk = new long[97];
            long n = 0;
            while (n < total)
            {
                int len = (int)Math.Min(chunk.Length, total - n);
                for (int i = 0; i < len; i++) chunk[i] = n + i;
                if (ring.TryWrite(chunk.AsSpan(0, len))) n += len;
                else Thread.SpinWait(20);
            }
        });
        var consumer = new Thread(() =>
        {
            var buf = new long[131];
            while (consumed < total)
            {
                int got = ring.Read(buf);
                for (int i = 0; i < got; i++)
                    if (buf[i] != consumed + i) corrupted = true;
                consumed += got;
                if (got == 0) Thread.SpinWait(20);
            }
        });
        producer.Start(); consumer.Start();
        producer.Join(TimeSpan.FromSeconds(20)).Should().BeTrue();
        consumer.Join(TimeSpan.FromSeconds(20)).Should().BeTrue();
        corrupted.Should().BeFalse();
        consumed.Should().Be(total);
    }
}
