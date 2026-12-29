cmake_minimum_required(VERSION 3.18)
project(pelagrade_media C)

add_library(pelagrade_media SHARED frames.c)
target_include_directories(pelagrade_media PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/../../../../../../../engine/include)
target_compile_options(pelagrade_media PRIVATE -O3 -Wall -Wextra)
