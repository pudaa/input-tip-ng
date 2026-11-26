# 统计 caret 日志里「光标来源」的连续段：单拍段越少，牌子越不会在光标与鼠标之间跳。
#
# 用法（日志在 %LOCALAPPDATA%\input-tip-ng\logs）：
#   awk -v from="2026-11-26 19:10:00" -v to="2026-11-26 19:40:00" -v proc="Typora.exe" \
#       -f tools/caret-segments.awk caret-2026-11-26.log
#
# from/to 为空表示不限；proc 为空表示所有进程。段内拍数统计的是日志行数，
# 而日志是 300ms 一行，所以「单拍段」= 一次只持续一拍（约 0.3 秒）的来源切换。
/caret=/ {
  ts = substr($0, 2, 23);
  src = $0; sub(/.*src=/, "", src); sub(/[ \t].*/, "", src);
  p = $0; sub(/.*proc=/, "", p); sub(/[ \t].*/, "", p);
  if (from != "" && ts < from) next;
  if (to != "" && ts >= to) next;
  if (proc != "" && p != proc) next;
  seg = src " " p;
  if (seg != prev) {
    if (prev != "") {
      total++;
      if (n == 1) single++;
      if (src_mouse && n == 1) msingle++;
      count[prev]++; if (n == 1) single_of[prev]++;
    }
    prev = seg; src_mouse = (src == "mouse"); n = 0;
  }
  n++;
}
END {
  if (prev != "") {
    total++;
    if (n == 1) single++;
    if (src_mouse && n == 1) msingle++;
    count[prev]++; if (n == 1) single_of[prev]++;
  }
  printf "段总数 %d，单拍段 %d（%.0f%%），单拍 mouse 段 %d\n", total, single, (total ? single * 100 / total : 0), msingle;
  for (k in count) printf "  %-24s 段 %4d  单拍 %4d\n", k, count[k], single_of[k];
}
