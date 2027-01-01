# Cliente Torrent

Cliente de torrent para Windows que **continua os downloads já começados no uTorrent** e gerencia novos.
É um único `.exe`, em português, sem instalação. Feito em Rust.

**[Baixar a versão mais recente](https://github.com/IgorBressan/cliente-torrent/releases/latest)** (Windows 10 ou 11, 64 bits)

![Janela principal](docs/tela.png)

## Recursos

- **Importa do uTorrent:** pastas, progresso, arquivos desmarcados, trackers, totais, rótulos e estado (ativo ou parado).
- **Novos torrents:** arquivo `.torrent`, link magnet ou arrastar e soltar, com escolha dos arquivos.
- **Links magnet:** opcionalmente, abre os que você clica no navegador e oferece os que você copia.
- **Bandeja do sistema:** fechar a janela mantém os downloads; o ícone mostra o status e permite abrir ou sair.
- **Iniciar com o Windows:** opcional, direto na bandeja.
- **Disco desligado:** o torrent espera e continua sozinho quando o disco volta.
- **Controle:** limites de velocidade e de torrents simultâneos, verificação de arquivos, DHT, UPnP, tema claro e escuro.

## Como usar

1. Baixe o `ClienteTorrent.zip` e escolha **Extrair tudo**. Coloque o `.exe` em uma pasta definitiva.
2. Feche o uTorrent por completo, inclusive o ícone perto do relógio.
3. Abra o `ClienteTorrent.exe`. O programa não tem assinatura digital, então o Windows pode mostrar um aviso:
   clique em **Mais informações** e em **Executar assim mesmo**.
4. Clique em **Importar do uTorrent**, escolha os torrents e confirme. Comece com um ou dois e confira o progresso.

Cada arquivo é verificado e só o que falta é baixado. Arquivos `.!ut` voltam ao nome normal ao terminar.
A pasta do uTorrent é apenas lida. Não use os mesmos torrents nos dois programas ao mesmo tempo.

### Bandeja do sistema

![Menu da bandeja](docs/bandeja.png)

- Fechar no **X** não encerra o programa. Para encerrar, clique no ícone com o botão direito e escolha **Sair**.
- Clique no ícone para reabrir a janela. Se não o encontrar, procure atrás da setinha **^**.
- Para o X encerrar o programa, desmarque a opção em **Configurações**.

### Iniciar com o Windows

Marque a opção em **Configurações** e salve. Se mudar o `.exe` de pasta, abra-o uma vez para atualizar o endereço.

### Links magnet

As duas opções ficam em **Configurações** e vêm desmarcadas. O programa sempre pede confirmação antes de baixar.

- **Abrir aqui os links magnet clicados no navegador:** se outro programa já for o padrão, o Windows exige que você
  faça a troca. O Cliente Torrent abre a tela certa; escolha-o para **MAGNET**. Ao desmarcar, o programa anterior volta.
- **Oferecer os links magnet que eu copiar:** basta copiar o link em qualquer programa. Só textos formados por links
  magnet são aproveitados; o resto é ignorado, e nada do que você copia é guardado ou enviado.

### Atualizar

Escolha **Sair** na bandeja e substitua o `.exe`. A lista e o progresso são mantidos.

### Remover

Desmarque **Iniciar com o Windows** e **Abrir aqui os links magnet**, salve, escolha **Sair**, apague o `.exe` e a pasta `%APPDATA%\ClienteTorrent`.
Os arquivos baixados não são apagados.

## Limites conhecidos

- Não há conexão criptografada (MSE/PE) nem suporte a torrents somente v2.
- Um arquivo é baixado ou não: não há prioridade alta ou baixa, nem download em ordem.
- Partes que cruzam a divisa com um arquivo desmarcado podem criar esse arquivo, incompleto.
- Os testes foram feitos no Linux e no Wine, com transferências locais. O uso em Windows real ainda está sendo validado.

## Problemas

A lista, as configurações, o progresso e o registro de erros (`erro.log`) ficam em `%APPDATA%\ClienteTorrent`.
Ao [relatar um problema](https://github.com/IgorBressan/cliente-torrent/issues), descreva o que aconteceu e inclua as
linhas do `erro.log`. Revise-as antes: elas podem conter nomes de pastas e de arquivos.

## Compilar

Requer Rust recente (testado com a versão 1.100.1).

```bash
cargo build --release
```

A partir do Linux, com o mingw-w64 instalado:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

Testes:

```bash
cargo test
```

| Arquivo | Função |
| --- | --- |
| `src/main.rs` | abertura, instância única e erros fatais |
| `src/ui.rs` | interface (egui) |
| `src/engine.rs` | lista, fila e controle dos torrents (librqbit) |
| `src/storage.rs` | leitura e gravação dos arquivos baixados |
| `src/utorrent.rs` | leitura dos dados do uTorrent |
| `src/tray.rs` | ícone da bandeja |
| `src/startup.rs` | iniciar com o Windows |
| `src/magnet.rs` | associação dos links magnet |
| `src/registry.rs` | acesso ao registro do Windows |
| `vendor/` | `librqbit-tracker-comms` 9.1.0 com uma correção para sistemas sem IPv6 (Apache-2.0) |

Veja o que mudou em cada versão no [CHANGELOG](CHANGELOG.md).

## Uso responsável

Baixe e compartilhe apenas conteúdo que você tem o direito de distribuir. Este projeto não tem relação com o uTorrent.
