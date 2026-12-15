#!/usr/bin/env ruby
# frozen_string_literal: true

# Writes and signs the update manifest of a release.
#
#   ruby sign-release.rb DIR PUBLIC_KEY_FILE KEY_ENV
#
# DIR holds the release files, flat. The script writes DIR/checksums.txt, one
# `<sha256>  <name>` line per file, and DIR/checksums.txt.sig, the raw 64-byte
# Ed25519 signature (no prehash) over the exact bytes of the manifest. That is
# what the updater checks (fastframe-update: checksums.txt, checksums.txt.sig,
# 32-byte hex publisher key).
#
# The private key (PEM, PKCS8) comes from the environment variable KEY_ENV and
# is removed from ENV as it is read. No subprocess sees it and no file holds
# it. It must match the public key in PUBLIC_KEY_FILE (32 bytes, hex). The
# script refuses unsafe names, symbolic links, directories, an existing
# manifest or signature, and a manifest above 1 MiB, and verifies what it wrote.
#
# Standard library only, so it runs on a stock CI runner without Bundler.

require 'digest'
require 'openssl'
require 'pathname'

class SignError < StandardError; end

LIMIT = 1024 * 1024
MANIFEST = 'checksums.txt'
# DER prefix of an Ed25519 SubjectPublicKeyInfo; the 32 key bytes follow.
PUBLIC_PREFIX = ['302a300506032b6570032100'].pack('H*').freeze
FILENAME = /\A[A-Za-z0-9][A-Za-z0-9._+\-]*\z/
ENTRY = /\A([0-9a-fA-F]{64})  ([A-Za-z0-9][A-Za-z0-9._+\-]*)\n\z/

def regular_file!(path)
  raise SignError, "release input must be a regular file: #{path.basename}" unless path.lstat.file?
end

def bounded_read(path, limit)
  regular_file!(path)
  bytes = File.binread(path, limit + 1) || ''.b
  raise SignError, 'release metadata exceeds size limit' if bytes.bytesize > limit

  bytes
end

# Creates the file, and never replaces one.
def write_new(path, bytes)
  File.open(path, File::WRONLY | File::CREAT | File::EXCL, 0o644) do |file|
    file.binmode
    file.write(bytes)
  end
end

def read_public_key(path)
  hex = bounded_read(Pathname.new(path), 128).strip
  raise SignError, 'public key must be 32 bytes encoded as hex' unless /\A[0-9a-fA-F]{64}\z/.match?(hex)

  OpenSSL::PKey.read(PUBLIC_PREFIX + [hex].pack('H*'))
end

def write_checksums(directory)
  directory = Pathname.new(directory).realpath
  output = directory / MANIFEST
  raise SignError, 'refusing to overwrite checksum output' if output.exist? || output.symlink?

  names = directory.children.map { |path| path.basename.to_s }.sort
  raise SignError, 'no release artifacts' if names.empty?
  raise SignError, 'ambiguous artifact filenames' unless names.map(&:downcase).uniq.length == names.length

  manifest = names.map do |name|
    raise SignError, 'invalid artifact filename' unless FILENAME.match?(name)
    raise SignError, 'signature already exists' if name == "#{MANIFEST}.sig"

    path = directory / name
    regular_file!(path)
    "#{Digest::SHA256.file(path).hexdigest}  #{name}\n"
  end.join
  raise SignError, 'release manifest exceeds 1 MiB' if manifest.bytesize > LIMIT

  write_new(output, manifest)
  output
end

# Every manifest line must be well formed and match a regular file beside it.
def verify_files(manifest, bytes)
  raise SignError, 'empty release manifest' if bytes.empty?

  own = [manifest.basename.to_s, "#{manifest.basename}.sig"].map(&:downcase)
  seen = {}
  bytes.each_line do |line|
    match = ENTRY.match(line)
    raise SignError, 'invalid release checksum entry' unless match

    digest, name = match.captures
    raise SignError, 'duplicate or self-referencing checksum entry' if seen[name.downcase] || own.include?(name.downcase)

    seen[name.downcase] = true
    path = manifest.dirname / name
    regular_file!(path)
    raise SignError, "release artifact checksum mismatch: #{name}" unless Digest::SHA256.file(path).hexdigest == digest.downcase
  end
end

def sign_manifest(manifest, public_key_file, key_env)
  raise SignError, 'invalid signing key variable name' unless /\A[A-Z][A-Z0-9_]*\z/.match?(key_env)

  pem = ENV.delete(key_env)
  raise SignError, 'missing signing key environment variable' if pem.nil? || pem.empty?

  key = OpenSSL::PKey.read(pem, '')
  trusted = read_public_key(public_key_file)
  unless key.oid == 'ED25519' && key.public_to_der == trusted.public_to_der
    raise SignError, 'signing key does not match trusted Ed25519 public key'
  end

  bytes = bounded_read(manifest, LIMIT)
  verify_files(manifest, bytes)
  signature = key.sign(nil, bytes)
  raise SignError, 'could not verify generated signature' unless signature.bytesize == 64 && trusted.verify(nil, signature, bytes)

  write_new(Pathname.new("#{manifest}.sig"), signature)
  # Read both files back as the updater will see them.
  written = bounded_read(Pathname.new("#{manifest}.sig"), 64)
  raise SignError, 'invalid release signature' unless written == signature && trusted.verify(nil, written, bounded_read(manifest, LIMIT))
rescue OpenSSL::OpenSSLError
  # Never show parser diagnostics from secret input.
  raise SignError, 'could not use Ed25519 signing key'
end

abort 'usage: ruby sign-release.rb DIR PUBLIC_KEY_FILE KEY_ENV' unless ARGV.length == 3

directory, public_key_file, key_env = ARGV
begin
  manifest = write_checksums(directory)
  sign_manifest(manifest, public_key_file, key_env)
  puts "Signed #{manifest.dirname / MANIFEST} (#{manifest.read.lines.length} files)"
rescue SignError, SystemCallError => e
  abort "sign-release: #{e.message}"
end
