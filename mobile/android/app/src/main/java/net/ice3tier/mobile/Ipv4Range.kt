package net.ice3tier.mobile

import java.net.Inet4Address
import java.net.InetAddress

/** 接口地址不一定是网络地址，比较双方较短前缀的有效位。 */
internal class Ipv4Range(address: Inet4Address, private val prefix: Int) {
    private val bits = address.bits()

    init {
        require(prefix in 1..32)
    }

    fun overlaps(other: InetAddress, length: Int): Boolean {
        if (other !is Inet4Address || length !in 1..32) return false
        return ((bits xor other.bits()) ushr (32 - minOf(prefix, length))) == 0
    }

    private fun Inet4Address.bits() = address.fold(0) { acc, octet ->
        (acc shl 8) or (octet.toInt() and 0xff)
    }
}
