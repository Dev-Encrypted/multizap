# Especificação: personalização de tema

Estado: pedida pela mantenedora em 2026-12-13 ("um sistema de personalização
de tema profundo e detalhado; revise tudo que temos e faça todas as
implementações"). As escolhas abaixo seguem os limites do produto em
`AGENTS.md`: nada de motor de navegador, tudo nas três plataformas, e o
mínimo de ajustes novos, cada um com propósito.

## 1. Objetivo

Deixar a pessoa criar, ajustar e combinar temas dentro do MultiZap, com
prévia ao vivo e verificação de contraste, sem escrever JSON à mão, e fazer
"Seguir o sistema" usar os temas dela. Tudo o que o editor grava é um arquivo
de paleta comum na pasta de temas, a mesma fonte de verdade de hoje: o tema
salvo aparece no seletor, pode ser editado à mão, compartilhado e recarregado
como qualquer outro.

## 2. O que existe hoje (revisão)

- Temas embutidos: Seguir o sistema (Verde claro ou escuro), Claro, Escuro e
  Messages (cinzas do macOS, balões com rabicho, vidro). `ThemeChoice` em
  `src/settings.rs`, paletas em `src/theme.rs`.
- Temas personalizados: arquivos JSON na pasta `themes` (fastframe-theme),
  com `base` (`dark` ou `light`) e `colors` (21 nomes, `#RRGGBB` ou
  `#RRGGBBAA`). O formato rejeita campos desconhecidos e só carrega cores. As
  paletas compartilhadas com o Spotifast são instaladas como arquivos; no
  Linux, o Omarchy entra como tema do sistema. A última paleta válida fica em
  cache nas configurações (`custom_theme_cache`, `system_theme_cache`).
- Fonte (Inter ou a do sistema), papel de parede (cor por modo claro e
  escuro, rabiscos, imagem por conta), zoom e barra de título própria.

Problemas achados na revisão:

1. Um arquivo curto com só `accent` mantém o `accent_hover` do tema embutido
   e o `on_accent` do tema embutido, que pode não ler sobre o destaque novo. A
   documentação promete que um tema pode ser só uma cor de destaque.
2. Um arquivo com `surface` e sem `surface_hover`/`surface_active` mantém o
   realce e a seleção nos tons do tema embutido.
3. Um arquivo com `text`, `panel` ou `window` e sem `secondary`/`dim` mantém
   os cinzas do tema embutido, que podem ficar abaixo de 4,5:1.
4. O mesmo vale para `outline` quando `panel` muda.
5. "Seguir o sistema" só alterna entre os dois temas embutidos: um tema personalizado
   fica preso a claro ou escuro, embora o fastframe-theme já ofereça `Pair`
   (um tema para o modo claro e outro para o escuro).
6. Criar um tema exige escrever JSON à mão, sem prévia e sem aviso de
   contraste.
7. O seletor de tema lista só nomes; nada mostra as cores de cada tema.

## 3. Requisitos

### 3.1 Derivação completa das cores (problemas 1 a 4)

`Palette::derive` (`src/theme.rs`) passa a completar, além do que já
completa, as cores abaixo, sempre só quando o arquivo não deu a cor e deu a
fonte dela. A ordem importa: primeiro estas, depois as da conversa que já
existem (que dependem de `surface`, `text` e `accent`).

| Cor | Fonte | Regra |
| --- | --- | --- |
| `accent_hover` | `accent` | `accent` misturado 20% em direção a `text` |
| `on_accent` | `accent` | entre `window` e `text`, a de maior contraste sobre `accent` |
| `surface_hover` | `surface` | `surface` misturado 6% em direção a `text` |
| `surface_active` | `surface` | `surface` misturado 12% em direção a `text` |
| `outline` | `panel` | `panel` misturado 10% em direção a `text` |
| `secondary` | `text`, `panel` ou `window` | `text` misturado 35% em direção a `panel`, depois levado em direção a `text` até 4,5:1 sobre `panel`, `window` e `surface` |
| `dim` | `text`, `panel` ou `window` | o mesmo com 45% |

As proporções viram constantes nomeadas. Nenhuma paleta compartilhada nem o
modelo do Omarchy pode mudar: eles dão todas essas cores (um teste confere).

### 3.2 Editor de tema (problema 6)

Configurações → Aparência ganha, sob o seletor de tema, o botão
**Personalizar…**, que abre a página `Page::ThemeEditor` (ao lado de
`Page::Wallpaper`, com o mesmo desenho: coluna de controles à esquerda,
prévia à direita).

**Rascunho.** Lógica sem interface em `src/theme_editor.rs`:

- `COLORS`: as 21 cores em ordem estável, cada uma com nome do arquivo,
  grupo, rótulo e descrição (fonte em inglês para o gettext), se tem
  derivação automática e se aceita transparência (`shadow`, `overlay`).
  Grupos: Superfícies (`window`, `panel`, `surface`, `surface_hover`,
  `surface_active`, `outline`, `overlay`, `shadow`), Texto (`text`,
  `secondary`, `dim`), Destaque (`accent`, `accent_hover`, `on_accent`,
  `link`, `read`), Conversa (`chat`, `bubble_in`, `bubble_out`), Estados
  (`danger`, `warning`).
- `Palette::get(name)` em `theme.rs`, espelho de `set`; um teste confere que
  `get`, `set` e `COLORS` cobrem os mesmos 21 nomes.
- `Draft { name, base, given, origin }`: nome mostrado, base clara ou escura,
  as cores dadas (as demais são automáticas) e o arquivo de origem quando o
  rascunho veio de um tema da pasta.
- `Draft::palette()` tem exatamente a semântica de `parse_palette`: base,
  depois cada cor dada, depois `derive` com as dadas. Um teste confere
  `palette() == parse_palette(&to_json())`.
- `Draft::from_palette(palette, ..)`: base pelo `dark` da paleta e o menor
  conjunto de cores dadas que reproduz a paleta: começa pelas que diferem da
  base e acrescenta as que ainda diferem depois da derivação até ficar igual.
  Um teste confere isso em todas as embutidas e compartilhadas. O formato não
  carrega a forma do balão: partir do Messages dá as cores dele com balões
  arredondados.
- `Draft::to_json()`: JSON legível com `base` e só as cores dadas, na ordem de
  `COLORS`; `#RRGGBB`, ou `#RRGGBBAA` (não pré-multiplicado) quando há
  transparência.
- Nome de arquivo (`filename_for`): sem espaços nas pontas, não vazio, até 64
  caracteres, sem `/ \ : * ? " < > |` nem caracteres de controle, sem ponto
  inicial, sem ponto ou espaço final, sem nomes reservados do Windows (CON,
  PRN, AUX, NUL, COM1 a COM9, LPT1 a LPT9, com ou sem extensão), diferente de
  `omarchy` em qualquer caixa. Resultado: `<nome>.json`, e
  `fastframe_theme::display_name` devolve o nome.
- Contraste (`checks`): pares com o mínimo WCAG e a razão atual: `text` sobre
  `window`, `panel`, `surface`, `overlay`, `bubble_in` e `bubble_out` (4,5);
  `secondary` e `dim` sobre `panel` (4,5); `on_accent` sobre `accent` (4,5);
  `link` sobre `bubble_in` (4,5); `accent` sobre `panel` (3,0); `danger`
  sobre `panel` (3,0).

**Estado na janela.** O rascunho é da janela, como a paleta:
`App::theme_editor: Option<Draft>`. Enquanto a página do editor está na tela
da conta ativa, `apply_theme` usa a paleta do rascunho (e a preferência clara
ou escura da base dele), sem a transição de revelação. Sair da página (Voltar,
Esc, o trilho) guarda o rascunho e a janela volta ao tema salvo; reabrir o
editor retoma o rascunho, que avisa "Alterações não salvas". Sem rascunho, o
editor parte do tema aplicado agora.

**Página.** Cabeçalho com Voltar e "Personalizar tema". Depois: campo de
nome; base Clara ou Escura; "Partir de" (MultiZap escuro, MultiZap claro e
cada tema do catálogo, sem o Omarchy ao vivo); as cores por grupo. Cada linha
de cor tem amostra que abre o seletor de cor do egui, rótulo, descrição curta,
campo hexadecimal (aceita `#RRGGBB` e `#RRGGBBAA`; um valor inválido não se
aplica e marca o campo), e, nas cores com derivação, o estado "Automática" ou
um botão para voltar a ela. A descrição fica inteira sob o nome, na largura
da linha; quando a coluna não deixa ao menos 120 pontos para o nome ao lado
do campo hexadecimal, o campo desce para baixo do nome. Um par de contraste abaixo do mínimo põe um aviso
nas linhas envolvidas, com a razão no texto de ajuda, e um resumo no topo
das cores. Ações: **Salvar**, **Descartar**, **Copiar JSON** e, quando o
rascunho veio de um arquivo da pasta, **Excluir tema…**. A prévia à direita
mostra o papel de parede com uma linha da lista de conversas, um balão
recebido com link, um balão enviado com os tiques de lido, um botão de
destaque e um texto de perigo, todos com as cores do rascunho; numa janela
estreita a prévia sai (a janela inteira já é a prévia).

**Salvar.** Valida o nome; se já existe outro arquivo com esse nome (que não
seja a origem do rascunho), pede confirmação para substituir. A gravação roda
fora da thread da interface (`fastframe_file::write` numa thread própria,
criando a pasta), e o resultado volta por canal, acordando a janela; é lido em
`background_frame`. Sucesso: seleciona o tema (`custom_theme` e o cache com a
paleta do rascunho), apaga o rascunho, volta às Configurações, recarrega o
catálogo e avisa "Tema salvo". Falha: avisa o erro e mantém o rascunho.
Enquanto grava, Salvar fica desativado. Se o tema de origem ocupa a vaga
clara ou escura de "Seguir o sistema" e a pessoa está nele, a vaga passa ao
arquivo salvo em vez de trocar para um tema fixo.

**Excluir.** Confirmação ("O arquivo é apagado da pasta de temas"), remoção
numa thread própria, e no sucesso: se era o tema selecionado, volta a Seguir
o sistema; limpa as vagas de "Seguir o sistema" que o usavam; apaga o
rascunho, volta às Configurações e recarrega o catálogo. Uma paleta
compartilhada apagada não volta (o fastframe-theme já cuida disso).

**Copiar JSON** põe `to_json()` na área de transferência e avisa.

### 3.3 Tema claro e escuro em "Seguir o sistema" (problema 5)

- `impl fastframe_theme::PaletteBase for Palette`.
- `Settings::theme_pair: fastframe_theme::Pair<Palette>`, serializado como
  `theme_pair` e omitido quando vazio.
- Resolução, num lugar só: tema personalizado escolhido, senão Omarchy quando
  seguido, senão, em Seguir o sistema, `theme_pair.palette(base)` com a base
  do modo do sistema. Um par vazio é exatamente o tema embutido.
- O catálogo lê primeiro o tema escolhido e os dois arquivos do par; depois de
  cada varredura, `Pair::refresh` atualiza o cache e salva as configurações.
- Em Aparência, com Seguir o sistema escolhido e sem Omarchy, duas linhas:
  **Tema claro** e **Tema escuro**, cada uma com "MultiZap" e os temas daquela
  base, e o estado da vaga (carregando, indisponível) como o seletor de tema
  já mostra.

### 3.4 Amostras no seletor de tema (problema 7)

Cada opção do seletor de tema e dos seletores do par mostra quatro amostras
pequenas (`window`, `surface`, `accent`, `bubble_out`) da paleta daquela
opção; Seguir o sistema mostra a do modo atual.

## 4. Fora do escopo

- Forma do balão em temas personalizados: o formato do arquivo é
  compartilhado e só aceita cores, e o estilo Messages está ligado ao vidro da
  janela e ao gradiente azul dele.
- Raio dos cantos e densidade das linhas: constantes usadas em mais de cem
  pontos da interface; seria uma refatoração separada.
- Tamanho do texto das mensagens: o zoom já cobre.
- Importar um arquivo de qualquer lugar: a pasta de temas já é o caminho.

## 5. Testes

- Derivação: arquivo só com `accent` deriva `accent_hover` e um `on_accent`
  legível; só com `surface` deriva realce e seleção; `secondary` e `dim`
  derivados passam de 4,5:1; paletas compartilhadas não mudam.
- Rascunho: ida e volta pelo JSON, menor conjunto em todas as embutidas e
  compartilhadas, transparência, nomes de arquivo válidos e recusados.
- App: o rascunho só pinta a janela com a página aberta; salvar grava,
  seleciona e recarrega; falha mantém o rascunho; substituir pede
  confirmação; excluir volta a Seguir o sistema e limpa o par.
- Par: serialização, vaga danificada, resolução clara e escura, refresh.
- Demo: `--demo-page theme-editor` e o teste de layout de todas as telas.

## 6. Documentação

`docs/_reference/themes.md` (o editor, as cores automáticas, o par claro e
escuro) e `docs/_reference/settings-and-files.md` (`theme_pair`, o editor).

## 7. Critério de pronto

As verificações completas de `AGENTS.md` passam, as telas novas foram vistas
numa captura da demo, e as cadeias novas estão nos catálogos de tradução.
