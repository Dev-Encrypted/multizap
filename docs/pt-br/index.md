---
title: WhatsApp para Linux
description: O WhatsApp não tem app para Linux. O MultiZap é um cliente nativo de WhatsApp para Linux, macOS e Windows, em Rust, sem navegador por dentro.
permalink: /pt-br/
lang: pt-BR
seo:
  title: "WhatsApp para Linux: um app nativo"
alternates:
  - lang: en
    url: /whatsapp-on-linux/
  - lang: pt-BR
    url: /pt-br/
---

O WhatsApp tem apps para celular, Windows e macOS, e nenhum para Linux. No
Linux, sobram três caminhos:

- **O WhatsApp Web numa aba do navegador.** Funciona em qualquer lugar, mas é
  uma aba: fecha junto com o navegador, e a página com os processos do
  navegador ocupa cerca de um gigabyte de memória.
- **Um app que embrulha o WhatsApp Web.** Dá ao WhatsApp uma janela e um
  ícone na bandeja, mas por dentro continua sendo a página web com um motor de
  navegador.
- **Um cliente nativo como o MultiZap.** Ele fala diretamente o protocolo de
  dispositivos conectados do WhatsApp, sem página web e sem navegador.

O MultiZap é um único programa escrito em Rust. O próprio MultiZap ainda não foi
medido. O ZapFast, o projeto do qual ele é um fork, foi medido em testes no
Linux: abriu em menos de um segundo e usou cerca de 200 MB de memória, contra
1,13 GB do WhatsApp Web com os processos do Chromium.
[Veja as medições]({{ '/benchmarks/' | relative_url }}) (em inglês).

<img class="VPImage dark" src="{{ '/screenshot.png' | relative_url }}" alt="O MultiZap mostrando uma conversa com um anexo, mensagens de voz, reações, uma resposta citada e uma prévia de link" width="1800" height="1360">
<img class="VPImage light" src="{{ '/screenshot-light.png' | relative_url }}" alt="O MultiZap mostrando uma conversa com um anexo, mensagens de voz, reações, uma resposta citada e uma prévia de link" width="1800" height="1360">

A maior parte do app já está em português do Brasil, e ele segue o idioma
do seu sistema.

## Como instalar

Baixe o arquivo do seu sistema na [página de download]({{ '/download/#linux' | relative_url }})
(em inglês): um `.deb` para Debian, Ubuntu, Linux Mint e Pop!_OS, um `.rpm`
para Fedora e openSUSE, um pacote Flatpak, um AppImage (que também serve para
Arch, Manjaro, CachyOS e Omarchy) ou o arquivo `.tar.gz`, para processadores
Intel/AMD ou ARM (o pacote Flatpak é só para Intel/AMD). Quem usa Nix pode
instalar pelo flake e pelo Home Manager. O MultiZap ainda não tem repositório
de pacotes, então a instalação é manual, e a página explica como.

Também há versões para [macOS e Windows]({{ '/download/' | relative_url }}).

Depois, abra o MultiZap e conecte pelo celular, em **Dispositivos
conectados**, com o QR code ou com um código enviado ao seu número.

## O que ele faz

- **Suas conversas guardadas no computador.** As mensagens ficam num arquivo
  criptografado, com a chave no chaveiro do sistema, e as mais antigas vêm do
  celular conforme você rola a conversa.
- **Chamadas de voz e de vídeo.** Faça e atenda chamadas individuais,
  escolhendo microfone, alto-falante e câmera.
- **Continua aberto.** Fechar a janela deixa o MultiZap na bandeja, e as
  notificações abrem a conversa na mensagem que anunciaram.
- **Com a cara do seu desktop.** Tema claro, escuro ou o do sistema, temas de
  cores próprios e, no Omarchy, o tema do seu desktop.
- **Vários números.** Conecte mais de um número de WhatsApp e alterne entre
  eles na mesma janela.
- **Assistentes de IA, se você quiser.** Desligado até você ligar: um cliente
  de IA no computador, como o Claude Desktop ou o Claude Code, lê e busca os
  chats que você escolher e escreve rascunhos que você revisa e envia.

## Perguntas

### Dá para instalar o WhatsApp no Linux?

O app oficial do WhatsApp, não: ele não existe. Dá para usar o WhatsApp Web
no navegador ou instalar um cliente como o MultiZap, que se conecta à sua conta
do mesmo jeito que o WhatsApp Web.

### Como usar o WhatsApp no Ubuntu?

Baixe o `.deb` na [página de download]({{ '/download/#debian-and-ubuntu' | relative_url }}),
instale com `sudo apt install ./multizap_*_amd64.deb`, abra o MultiZap pelos
seus apps e escaneie o QR code com o celular em **Dispositivos conectados**.

### O celular precisa ficar ligado?

Não. O MultiZap é um dispositivo conectado, como o WhatsApp Web, então envia e
recebe mensagens com o celular desligado. O histórico mais antigo vem do
celular, então buscar mensagens além das que o MultiZap já guardou espera o
celular ficar online.

### É gratuito?

Sim. O MultiZap é código aberto, sob a licença MIT, e o código está
[no GitHub](https://github.com/Dev-Encrypted/multizap).

### É seguro para a minha conta?

O MultiZap é um cliente não oficial, e usar um pode ir contra os termos do
WhatsApp. Ele se conecta como um dispositivo comum e nunca automatiza nem
envia mensagens em massa, mas o WhatsApp ainda pode restringir contas que
usam clientes não oficiais. Os assistentes de IA opcionais só leem os chats
que você escolhe e escrevem rascunhos: toda mensagem sai pelo seu clique, e o
que o assistente lê vai para a empresa que o oferece.

O MultiZap é um projeto independente, sem vínculo com o WhatsApp LLC ou a Meta.
WhatsApp é uma marca registrada do WhatsApp LLC.
