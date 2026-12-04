import socket, time
BS = b"\\"
time.sleep(0.6)
t = socket.create_connection(("127.0.0.1", 47320)); t.sendall(b"foo 1 2;\nfoo bar;\nnobody 3;\n"); time.sleep(0.1); t.close()
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for p in [b"a 1; b 2;\n", b"noeol 5;", b"x " + BS + b"$1;\n", b"7, 8;\n", b"semi" + BS + b"; esc;\n"]:
    u.sendto(p, ("127.0.0.1", 47321)); time.sleep(0.05)
c = socket.create_connection(("127.0.0.1", 47322)); c.sendall(b"part"); time.sleep(0.05); c.sendall(b"ial 1; two" + BS + b"; x 2;three"); time.sleep(0.05)
d = socket.create_connection(("127.0.0.1", 47322)); d.sendall(b"other 9;"); time.sleep(0.05); c.sendall(b" 3;"); time.sleep(0.05); c.close(); d.close()
