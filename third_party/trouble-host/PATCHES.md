# Local changes

Base: crates.io trouble-host 0.8.0, upstream revision
`42e3e04de00db3951b126741e1f3602bfdf5df47`, `host` directory.
License: Apache-2.0 OR MIT, as declared by upstream.

`StackBuilder::set_controller_address_resolution(false)` disables controller
resolving-list synchronization. The default remains enabled, preserving upstream
behavior. MT2502 uses a stable local public address and software peer IRK
resolution because its BLE 4.0 controller lacks the BLE 4.2 privacy HCI commands.
The software SMP, P-256, AES/CMAC and pairing protocol are unchanged.

The security manager defers creation of its LESC keypair until normal host startup
installs the controller RNG seed. Construction no longer performs a throwaway
P-256 multiplication using the initial zero seed. Pairing operations reject an
uninitialized keypair. Real key generation and ECDH use the existing RustCrypto
implementation; keys and random material are not logged.
