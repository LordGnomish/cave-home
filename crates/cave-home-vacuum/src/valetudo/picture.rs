// SPDX-License-Identifier: Apache-2.0
//! A small picture of the map: the rooms with their names, the way of the robot
//! and where it is, as SVG.
//!
//! It is made for a page on an old tablet: simple shapes, no script, no style
//! sheet, and never more than [`LARGEST`] bytes, whatever the map is like.

use super::map::{Kind, Map, Point, Row};
use std::fmt::Write;

/// The largest picture, in bytes.
pub const LARGEST: usize = 64 * 1024;

/// How many cells a picture has at first, along its longer side.
const CELLS: u32 = 160;

/// How many points of the way are drawn at most.
const MOST_POINTS: usize = 1000;

/// How wide and high a cell is in the picture. Points lie between them.
const SCALE: i64 = 10;

/// Colours for the rooms. Two rooms next to each other have different ones as
/// long as there are enough.
const COLOURS: [&str; 6] = [
    "#a6cee3", "#fdbf6f", "#b2df8a", "#cab2d6", "#ffe08a", "#f4b6b6",
];
const FLOOR: &str = "#dddddd";
const WALL: &str = "#555555";

/// How many cells apart two rooms are next to each other: mostly there is a wall
/// between them.
const NEAR: usize = 4;

/// What is in a cell: nothing, or a number that begins with 1.
type Cell = u16;
const EMPTY: Cell = 0;
const PLAIN: Cell = 1;
const STONE: Cell = 2;
const FIRST_ROOM: Cell = 3;

fn cell_of(kind: Kind) -> Cell {
    match kind {
        Kind::Floor => PLAIN,
        Kind::Wall => STONE,
        Kind::Room(place) => Cell::try_from(place).unwrap_or_default() + FIRST_ROOM,
    }
}

/// The part of the map that there is something on, in pixels: where it begins
/// and how large it is.
struct Frame {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Frame {
    fn of(map: &Map) -> Option<Self> {
        let rows = || map.layers.iter().flat_map(|layer| &layer.rows);
        let x = rows().map(|row| row.x).min()?;
        let y = rows().map(|row| row.y).min()?;
        let right = rows().map(|row| row.x + row.count).max()?;
        let bottom = rows().map(|row| row.y + 1).max()?;
        Some(Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }
}

/// The map in cells of `step` pixels each.
struct Grid {
    frame: Frame,
    step: u32,
    width: usize,
    height: usize,
    cells: Vec<Cell>,
}

fn size(number: u32) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

impl Grid {
    fn of(map: &Map, frame: Frame, step: u32) -> Self {
        let width = size(frame.width.div_ceil(step));
        let height = size(frame.height.div_ceil(step));
        let mut grid = Self {
            cells: vec![EMPTY; width * height],
            frame,
            step,
            width,
            height,
        };
        // The walls come last: they are thin, and would vanish below a room.
        let is_wall = |kind| kind == Kind::Wall;
        let (walls, others): (Vec<_>, Vec<_>) =
            map.layers.iter().partition(|layer| is_wall(layer.kind));
        for layer in others.into_iter().chain(walls) {
            let cell = cell_of(layer.kind);
            for row in &layer.rows {
                grid.fill(row, cell);
            }
        }
        grid
    }

    fn fill(&mut self, row: &Row, cell: Cell) {
        let column = |x: u32| size((x - self.frame.x) / self.step);
        let line = size((row.y - self.frame.y) / self.step) * self.width;
        let cells = line + column(row.x)..=line + column(row.x + row.count - 1);
        if let Some(cells) = self.cells.get_mut(cells) {
            cells.fill(cell);
        }
    }

    fn lines(&self) -> impl Iterator<Item = &[Cell]> {
        self.cells.chunks(self.width.max(1))
    }

    /// A colour for each room that none of its neighbours has.
    fn colours(&self, rooms: usize) -> Vec<usize> {
        let mut neighbours = vec![vec![false; rooms]; rooms];
        let place = |cell: Cell| Some(usize::from(cell.checked_sub(FIRST_ROOM)?));
        let mut meet = |one: Cell, other: Cell| {
            if let (Some(one), Some(other)) = (place(one), place(other)) {
                if one != other && one < rooms && other < rooms {
                    neighbours[one][other] = true;
                    neighbours[other][one] = true;
                }
            }
        };
        for line in self.lines() {
            for near in line.windows(NEAR) {
                for other in near {
                    meet(near[0], *other);
                }
            }
        }
        for (at, cell) in self.cells.iter().enumerate() {
            for below in 1..NEAR {
                if let Some(other) = self.cells.get(at + below * self.width) {
                    meet(*cell, *other);
                }
            }
        }
        let mut colours: Vec<usize> = Vec::new();
        for (room, near) in neighbours.iter().enumerate() {
            let is_free = |colour: &usize| {
                let mut others = colours.iter().enumerate();
                !others.any(|(other, taken)| near[other] && taken == colour)
            };
            let colour = (0..COLOURS.len()).find(is_free);
            colours.push(colour.unwrap_or(room % COLOURS.len()));
        }
        colours
    }

    /// The outline of everything that is `cell`: a rectangle for each run of
    /// cells, as high as it stays the same.
    fn shape(&self, cell: Cell) -> String {
        let mut shape = String::new();
        // Where a rectangle begins and ends, and the line it began in.
        let mut open: Vec<(usize, usize, usize)> = Vec::new();
        let mut close = |(from, to, top): (usize, usize, usize), bottom: usize| {
            let (width, height) = (to - from, bottom - top);
            // Writing to a text does not fail.
            let _ = write!(shape, "M{from}0 {top}0h{width}0v{height}0h-{width}0z");
        };
        for (at, line) in self.lines().enumerate() {
            let mut runs = Vec::new();
            let mut start = None;
            for (column, now) in line.iter().chain(std::iter::once(&EMPTY)).enumerate() {
                match (start, *now == cell) {
                    (None, true) => start = Some(column),
                    (Some(from), false) => {
                        runs.push((from, column));
                        start = None;
                    }
                    _ => {}
                }
            }
            open.retain(|run| {
                let stays = runs.contains(&(run.0, run.1));
                if !stays {
                    close(*run, at);
                }
                stays
            });
            for (from, to) in runs {
                if !open.iter().any(|run| (run.0, run.1) == (from, to)) {
                    open.push((from, to, at));
                }
            }
        }
        for run in open {
            close(run, self.height);
        }
        shape
    }

    /// Where the name of `cell` goes: into the middle of its longest run next to
    /// the middle of the room.
    fn middle(&self, cell: Cell) -> Option<(usize, usize)> {
        let mut lines = self.lines().enumerate();
        let has_it = |(_, line): &(usize, &[Cell])| line.contains(&cell);
        let first = lines.find(has_it)?.0;
        let last = self.lines().enumerate().filter(has_it).last()?.0;
        let line = usize::midpoint(first, last);
        let line = self
            .lines()
            .skip(line)
            .position(|line| line.contains(&cell))?
            + line;
        let cells = self.lines().nth(line)?;
        let longest = cells
            .chunk_by(|one, other| one == other)
            .scan(0, |from, run| {
                let start = *from;
                *from += run.len();
                Some((start, run))
            })
            .filter(|(_, run)| run.first() == Some(&cell))
            .max_by_key(|(_, run)| run.len());
        longest.map(|(start, run)| (start + run.len() / 2, line))
    }

    /// `point` of `map` in the units of the picture.
    fn place(&self, map: &Map, point: Point) -> (i64, i64) {
        let pixel = i64::from(map.pixel);
        let place = |at: i32, from: u32| {
            let at = i64::from(at) - i64::from(from) * pixel;
            at * SCALE / (pixel * i64::from(self.step))
        };
        (place(point.x, self.frame.x), place(point.y, self.frame.y))
    }

    /// Whether something is drawn that far out. A robot that is lost can be
    /// anywhere.
    fn is_within(&self, (x, y): (i64, i64)) -> bool {
        let limit = |cells: usize| i64::try_from(cells).unwrap_or(i64::MAX / SCALE) * SCALE;
        (0..=limit(self.width)).contains(&x) && (0..=limit(self.height)).contains(&y)
    }

    /// The ways, without the points that lie next to each other.
    fn ways(&self, map: &Map) -> String {
        let points: usize = map.ways.iter().map(Vec::len).sum();
        let every = points.div_ceil(MOST_POINTS).max(1);
        let mut shape = String::new();
        for way in &map.ways {
            let last = way.len().saturating_sub(1);
            let points = way.iter().enumerate();
            let points = points.filter(|(at, _)| at % every == 0 || *at == last);
            let mut before = None;
            for (_, point) in points {
                let place = self.place(map, *point);
                if !self.is_within(place) {
                    before = None;
                    continue;
                }
                if before != Some(place) {
                    let letter = if before.is_none() { 'M' } else { 'L' };
                    let _ = write!(shape, "{letter}{} {}", place.0, place.1);
                }
                before = Some(place);
            }
        }
        shape
    }

    fn draw(&self, map: &Map) -> String {
        let (width, height) = (self.width, self.height);
        let mut picture = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width}0 {height}0\">"
        );
        let mut fill = |cell, colour: &str| {
            let shape = self.shape(cell);
            if !shape.is_empty() {
                let _ = write!(picture, "<path fill=\"{colour}\" d=\"{shape}\"/>");
            }
        };
        fill(PLAIN, FLOOR);
        let colours = self.colours(map.rooms.len());
        for (place, colour) in colours.iter().enumerate() {
            fill(cell_of(Kind::Room(place)), COLOURS[*colour]);
        }
        fill(STONE, WALL);
        let ways = self.ways(map);
        if !ways.is_empty() {
            let _ = write!(
                picture,
                "<path fill=\"none\" stroke=\"#ffffff\" stroke-width=\"5\" d=\"{ways}\"/>"
            );
        }
        let mut dot = |point: Option<Point>, colour: &str, size: u8| {
            let place = point.map(|point| self.place(map, point));
            if let Some((x, y)) = place.filter(|place| self.is_within(*place)) {
                let _ = write!(
                    picture,
                    "<circle cx=\"{x}\" cy=\"{y}\" r=\"{size}\" fill=\"{colour}\" \
                     stroke=\"#ffffff\" stroke-width=\"8\"/>"
                );
            }
        };
        dot(map.dock, "#2e7d32", 24);
        dot(map.robot, "#c62828", 30);
        // As large as can be read on a small picture, and the same for all.
        let letters = (width.max(height) * 10 / 30).max(10);
        for (place, room) in map.rooms.iter().enumerate() {
            if let Some((x, y)) = self.middle(cell_of(Kind::Room(place))) {
                let name = escaped(room.shown());
                let _ = write!(
                    picture,
                    "<text x=\"{x}5\" y=\"{y}5\" font-size=\"{letters}\" text-anchor=\"middle\" \
                     font-family=\"sans-serif\" fill=\"#222222\">{name}</text>"
                );
            }
        }
        picture.push_str("</svg>");
        picture
    }
}

/// `text` for the inside of an element.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            letter => escaped.push(letter),
        }
    }
    escaped
}

/// A picture of `map`, `None` if there is nothing on it. A map that would be
/// too large is drawn with larger cells.
pub fn draw(map: &Map) -> Option<String> {
    let longer = {
        let frame = Frame::of(map)?;
        frame.width.max(frame.height)
    };
    let mut step = longer.div_ceil(CELLS).max(1);
    loop {
        let picture = Grid::of(map, Frame::of(map)?, step).draw(map);
        if picture.len() <= LARGEST {
            return Some(picture);
        }
        if step >= longer {
            return None;
        }
        step *= 2;
    }
}
