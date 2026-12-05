#!/bin/sh
set -eu
prefix=$1
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
./configure --prefix="$prefix" --pkg-config-flags=--static \
  --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib" \
  --disable-autodetect --disable-network --disable-doc --disable-debug \
  --disable-ffplay --disable-avdevice --disable-everything --disable-hwaccels \
  --enable-gpl --enable-version3 --enable-libx264 --enable-libmp3lame \
  --enable-protocol=file,pipe \
  --enable-demuxer=mov,matroska,mpegts,flv,ogg,aac,mp3,wav,concat \
  --enable-muxer=mp4,matroska,webm,mp3,adts,mpegts \
  --enable-parser=aac,aac_latm,av1,h264,hevc,mpegaudio,opus,vorbis,vp8,vp9 \
  --enable-decoder=aac,aac_latm,av1,h264,hevc,mp3,opus,pcm_s16le,vorbis,vp8,vp9 \
  --enable-encoder=aac,libx264,libmp3lame \
  --enable-bsf=aac_adtstoasc,extract_extradata,h264_mp4toannexb,hevc_mp4toannexb \
  --enable-filter=aformat,anull,aresample,atrim,format,hflip,null,pad,scale,transpose,trim,vflip
