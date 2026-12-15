# Personalização da interface

Continuação de [personalizacao-de-tema.md](personalizacao-de-tema.md). O tema
e o editor de tema ficam como estão; este documento trata das opções rápidas de
cor, do papel de parede, da fonte, do tamanho do texto, do zoom e da
disposição das páginas (trilho, página inicial, lista de conversas, coluna de
contas e a própria página de Configurações).

## Objetivo

Deixar a pessoa ajustar a aparência e a disposição do MultiZap sem montar um
tema inteiro: escolher uma cor de destaque ou das bolhas com um clique, um fundo
de conversa em degradê, a fonte que tem instalada, o tamanho do texto das
mensagens, quais páginas o trilho mostra e em que ordem, por onde o app abre,
quão densa é a lista de conversas e como a coluna de contas aparece.

A dona aprovou acrescentar estas configurações (pedido de 14/12/2026: "Opção é
sempre bem vinda"), o que atende à regra "Fewer settings" do AGENTS.md. Som e
ícone do app ficam fora deste trabalho.

## Requisitos

Tudo vale em Linux, Windows e macOS, entra na busca das Configurações, é
traduzido nos 15 idiomas, aparece no site e tem teste. Nenhuma opção nova lê ou
envia nada ao WhatsApp.

### 1. Cores rápidas

Em Aparência, três linhas: **Cor de destaque**, **Suas mensagens** e
**Mensagens recebidas**. Cada uma mostra uma fileira de amostras prontas, uma
amostra **Personalizada…** com seletor de cor e **Do tema**, que volta à cor do
tema. São cores por cima do tema ativo, seja ele embutido, de arquivo ou da
dupla de Seguir o sistema.

- Ficam guardadas separadamente para o visual claro e o escuro, como as cores
  do papel de parede: a linha edita as do visual que está na tela.
- A cor de destaque refaz o que deriva dela, pelas mesmas regras de
  `Palette::derive`: destaque sob o ponteiro, texto sobre o destaque, link,
  tiques de lida e a cor das suas bolhas (a menos que **Suas mensagens** tenha
  cor própria).
- O texto dentro de uma bolha com cor própria continua legível: o texto do
  tema quando ele lê a 4,5:1 sobre a bolha, senão branco ou quase preto, o que
  ler melhor. Secundário, esmaecido, link e tiques seguem a mesma regra.
- O editor de tema começa do que está na tela, cores rápidas incluídas. Salvar
  um tema leva as cores rápidas do visual dele para dentro do arquivo e as
  limpa, para que não sejam aplicadas duas vezes.
- Enquanto o editor tem um rascunho, as cores rápidas não se aplicam por cima
  dele: a prévia é o rascunho.

### 2. Papel de parede

A página de papel de parede ganha, além das cores do WhatsApp:

- **Cor personalizada**: seletor de cor livre.
- **Degradês**: oito degradês prontos para cada visual e um **Degradê
  personalizado** com duas cores e a direção (vertical ou diagonal).
- Os rabiscos continuam opcionais por cima de qualquer cor ou degradê. A imagem
  própria continua tomando o lugar de tudo.
- Configurações antigas (`wallpaper_color` com o nome de uma cor) continuam
  carregando sem mudança.

### 3. Fonte

A linha **Fonte** oferece Inter (padrão), Sistema, **Fonte instalada…** e
**Arquivo de fonte…**.

- **Fonte instalada…** abre uma lista pesquisável das famílias instaladas, lida
  em segundo plano nas pastas que `fastframe_fonts::system::font_directories`
  devolve, com os nomes lidos pelo skrifa. A interface nunca espera a leitura.
- **Arquivo de fonte…** escolhe um `.ttf`, `.otf` ou `.ttc`; o app guarda uma
  cópia na pasta dele, como faz com a imagem do papel de parede.
- A face escolhida entra por `FontSetup::local_font`, que a põe na frente de
  todas as famílias da interface, com Inter atrás para os glifos que faltam.
  Limitação conhecida: a biblioteca aceita uma face só, então os pesos
  (médio, seminegrito, negrito) usam essa mesma face.
- O que fica salvo é o nome da família, o caminho e o índice da face. Se o
  arquivo sumir, o app volta para Inter e avisa uma vez.
- Os números tabulares (relógios e durações) continuam em Inter.

### 4. Texto das mensagens

**Tamanho do texto das mensagens**, de 12 a 20 pontos (padrão 14,5), separado
do zoom: vale para o corpo das mensagens, citações e o campo de escrever. As
estimativas de altura da conversa usam o mesmo valor.

### 5. Zoom

A linha de zoom mantém os botões e ganha um menu com os valores prontos (80% a
200%) e **Redefinir**. O zoom lido do arquivo de configurações passa a ser
limitado ao intervalo de 60% a 200%, o mesmo dos atalhos.

### 6. Coluna de contas

Com duas ou mais contas, a coluna de contas tem três modos, escolhidos nas
Configurações e pelos botões do cabeçalho dela: **Completa** (como hoje, 232
pontos), **Compacta** (só os avatares, uns 64 pontos, com o anel da cor do
estado da conexão, as conversas não lidas e uma dica com o nome e o estado) e
**Oculta**. O `show_account_column` atual é lido como Completa (`true`) ou
Oculta (`false`). O modo compacto entra nas mesmas regras de espaço de
`account_column::shown`, com a sua própria largura.

### 7. Trilho lateral

**Personalizar o trilho**: mostrar ou esconder e reordenar Chamadas,
Atualizações e Comunidades (grupo de cima) e Favoritas, Arquivadas e Não lidas
de todas as contas (grupo de baixo). Conversas, Configurações, Bloqueadas e o
seu avatar ficam fixos. Um destino escondido continua com o atalho de teclado.
Há **Restaurar padrão**. O que continua condicional (Arquivadas só com
conversas arquivadas, Não lidas de todas as contas só com duas contas) continua
assim quando mostrado. Arquivadas pode mudar de lugar, mas não ser escondida:
o trilho é o único caminho até as conversas arquivadas.

### 8. Página inicial

**Abrir em**: Conversas (padrão), Chamadas, Atualizações, Comunidades ou **Última
página usada**. Vale para todas as contas; a última página usada é guardada
quando muda.

### 9. Lista de conversas

- **Densidade**: Compacta (linha de 56 pontos, avatar de 40), Normal (68 e 48,
  como hoje) e Ampla (80 e 56). Só a lista de conversas muda; Chamadas,
  Comunidades e Atualizações ficam como estão.
- **Prévia da última mensagem**: mostrar ou esconder. Escondida, a linha mostra
  só o nome, a hora e os indicadores; "digitando…" e "gravando áudio…"
  continuam aparecendo.

### 10. Página de Configurações

- Aparência se divide em **Aparência** (tema, cores rápidas, papel de parede,
  idioma, barra de título própria), **Texto e zoom** (fonte, tamanho das
  mensagens, zoom) e **Layout** (coluna de contas, página inicial, trilho,
  lista de conversas). O idioma fica em Aparência, onde já estava e dentro da
  primeira tela; a barra de título é aparência da janela.
- As Configurações mostram uma seção por vez, nesta ordem: Conta, Aparência,
  Texto e zoom, Layout, Conversas, Notificações, Áudio e vídeo (trazida do
  ZapFast em 14/12/2026), Privacidade, Sistema, Arquivos e Sobre. Cada
  seção agrupa as opções em cartões, com linhas divisórias entre elas e um
  rótulo quando o cartão precisa de um (Cores, Interface, Sons, Mensagens,
  Conta do WhatsApp, Este computador). Em janela
  larga, um menu com o ícone de cada seção fica à esquerda da coluna; em
  janela estreita, a lista de seções vem primeiro e cada seção abre no lugar
  dela, com Voltar ou Esc de volta à lista. A busca continua cobrindo tudo.
  (Revisto em 14/12/2026: antes era uma página longa com um índice que rolava
  até a seção.)

## Abordagem

- Os campos novos ficam em `Settings` (globais), ao lado dos campos que já
  tratam do mesmo assunto, com `serde(default)` e leitura compatível do que
  já existe. Nenhuma segunda fonte de verdade: o papel de parede passa a ser um
  tipo que aceita o nome antigo, e a coluna de contas, um modo que aceita o
  `bool` antigo.
- As cores rápidas entram em `App::apply_theme`, depois de escolhida a paleta e
  antes de instalá-la, num passo de `theme.rs` que refaz só o que depende das
  cores trocadas.
- A lista de fontes instaladas é lida numa thread, como o catálogo de temas, e
  entregue à janela por canal.
- O tamanho do texto das mensagens sai das constantes para um valor lido pela
  interface, como `theme::set_font` faz com a fonte.
- O trilho lê a ordem e o que está escondido de `Settings`; o tipo do destino
  que vai para o arquivo mora em `model.rs`, não em `ui/`.
- A demo ganha estados para cada opção e testes de layout; o AGENTS.md
  descreve o trilho personalizável e os modos da coluna de contas.

## Riscos

- Fonte instalada: arquivos grandes, coleções `.ttc` e fontes sem os glifos
  básicos. `LocalFont::load` já recusa as inválidas; a lista mostra só as que
  carregam.
- Um peso só na fonte escolhida: a lista de conversas perde a diferença de
  peso entre lidas e não lidas; os indicadores de não lidas continuam.
- Cores rápidas e editor: o rascunho tem que mostrar o que vai ser salvo, sem
  as cores rápidas aplicadas duas vezes.
- Coluna compacta no macOS: os botões de semáforo moram no cabeçalho da coluna;
  no modo compacto eles precisam caber ou passar para o trilho, como quando a
  coluna está oculta.
- Muitas linhas novas nas Configurações: a divisão em seções e o menu existem
  para que cada página continue curta e fácil de percorrer.

## Critério de pronto

- Cada opção funciona, persiste entre execuções e tem teste.
- A demo mostra cada opção e os testes de layout passam.
- Traduções completas nos 15 catálogos, sem entradas aproximadas.
- Site e AGENTS.md atualizados.
- A bateria completa do AGENTS.md passa no Windows; Linux e macOS compilam pelo
  `cfg` e isso fica dito no relatório.
