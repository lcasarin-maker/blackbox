CC ?= gcc
CFLAGS ?= -O2 -Wall -Wextra -Werror -fPIC
LDFLAGS ?= -shared -ldl
PREFIX ?= $(HOME)/.local/lib/blackbox
TARGET = libbb_nvml_shim.so

.PHONY: all install clean

all: $(TARGET)

$(TARGET): bb_nvml_shim.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS)

install: $(TARGET)
	mkdir -p "$(PREFIX)"
	install -m 0755 $(TARGET) "$(PREFIX)/$(TARGET).tmp"
	mv -f "$(PREFIX)/$(TARGET).tmp" "$(PREFIX)/$(TARGET)"

clean:
	rm -f $(TARGET)
